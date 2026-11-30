#include "usb_link.h"

#include <stdatomic.h>
#include <string.h>

#include "driver/usb_serial_jtag.h"
#include "hal/usb_serial_jtag_ll.h"
#include "esp_check.h"
#include "esp_log.h"
#include "freertos/stream_buffer.h"
#include "freertos/task.h"

static const char *TAG = "usb";

#define RX_STREAM_SIZE 4096
#define DRIVER_BUF_SIZE 1024
/* ESP-IDF's RX interrupt empties the USB FIFO into this ring and silently drops the packet
 * when the ring is full (the return of xRingbufferSendFromISR is ignored), so the hardware
 * never NAKs the host. It must hold everything the host can have in flight: the update
 * window (8 UPDATE_DATA, about 2.3 KB with TLS and framing) plus margin. */
#define DRIVER_RX_BUF_SIZE 4096
/* usb_serial_jtag_write_bytes() queues all or nothing into a byte ring buffer of
 * DRIVER_BUF_SIZE: a write larger than the ring never fits and fails at once, every time (a
 * full link frame is 5 + 1024 bytes). Writes are cut to pieces that always fit. */
#define TX_CHUNK (DRIVER_BUF_SIZE / 2)
#define RX_CHUNK 256
/* Longest the RX task waits for room in the stream buffer before declaring an overflow. */
#define RX_STALL_MS 500
/* The RX task polls the connection state at least this often. */
#define RX_POLL_MS 20
/* ESP-IDF reports "disconnected" after 3 ms without a USB start-of-frame. A flash erase
 * during an update can delay that bookkeeping, so a disconnect only counts once it lasted
 * this long (a real unplug still ends the session within it; the host notices the link loss
 * on its own). */
#define DISCONNECT_CONFIRM_MS 200
/* The host was away this long (a reboot, a suspend, an unplug): when it is back, the USB block
 * is reset before the link is used again. Measured 2026-11-30 on a ThinkPad: after a warm
 * reboot (USB stays powered, the dongle keeps running) the USB-Serial-JTAG block took no more
 * data; neither a chip reset through RTS (the block survives it on purpose) nor any host-side
 * re-enumeration helped, only a power cut. Sector erases during an update last tens of ms. */
#define REATTACH_RESET_MS 1000
/* After a reset the host needs a moment to enumerate again: no second reset meanwhile. */
#define RESET_HOLDOFF_MS 5000

static StreamBufferHandle_t s_rx;
/* NULL until usb_link_init(): wakes before that (e.g. a tamper latch at boot) are dropped;
 * the consumer resets the link state before its first receive anyway. */
static _Atomic(TaskHandle_t) s_consumer;
static atomic_bool s_connected;
static atomic_bool s_hangup;
static atomic_bool s_woken;
static atomic_bool s_overflow;

static usb_serial_jtag_driver_config_t s_cfg = {.tx_buffer_size = DRIVER_BUF_SIZE, .rx_buffer_size = DRIVER_RX_BUF_SIZE};

/* Reset the USB-Serial-JTAG block (endpoints, FIFOs, PHY) while detached from the bus: the
 * host sees a disconnect and enumerates the device afresh, as after a replug. The driver's interrupt setup is part of
 * the block, so the driver is installed again. Only from the RX task, or before it runs. */
/* Pads off this long: the host's hub reports a disconnect (it needs 2.5 us of SE0; generous). */
#define DETACH_MS 100

static esp_err_t reset_block(void)
{
    if (usb_serial_jtag_is_driver_installed()) {
        ESP_RETURN_ON_ERROR(usb_serial_jtag_driver_uninstall(), TAG, "uninstall");
    }
    /* Detach first: a block reset alone also forgets the USB address while the host keeps
     * talking to the old one (2026-11-30: one enumeration only, the dongle stayed deaf).
     * With the pads off the host sees a disconnect and enumerates the clean block afresh. */
    usb_serial_jtag_ll_phy_enable_pad(false);
    vTaskDelay(pdMS_TO_TICKS(DETACH_MS));
    usb_serial_jtag_ll_reset_register();
    usb_serial_jtag_ll_phy_set_defaults(); /* pads on again: the host enumerates */
    ESP_RETURN_ON_ERROR(usb_serial_jtag_driver_install(&s_cfg), TAG, "install");
    /* The driver sends only from its "IN FIFO empty" interrupt and relies on that status being
     * set already (normally by the ROM's boot output); a reset clears it. An empty flush hands
     * the host a zero-length packet, its read sets the status again (2026-11-30: without
     * this the dongle never answered after the reset). */
    usb_serial_jtag_ll_txfifo_flush();
    return ESP_OK;
}

static pc_link_rx_t s_parser;
static pc_frame_t s_frame;

/* Moves received bytes into the stream buffer and watches the USB connection. */
static void rx_task(void *arg)
{
    (void)arg;
    static uint8_t buf[RX_CHUNK];
    TickType_t gone_since = 0, holdoff_until = 0;
    bool gone = false;
    for (;;) {
        int n = usb_serial_jtag_read_bytes(buf, sizeof(buf), pdMS_TO_TICKS(RX_POLL_MS));
        bool notify = false;
        if (n > 0) {
            /* Wait for room instead of dropping: meanwhile the USB FIFO fills and the
             * hardware NAKs the host, so a busy consumer (a flash erase during an update)
             * slows the host down without losing bytes. Only a consumer stuck for longer
             * makes the byte stream untrustworthy. */
            if (xStreamBufferSend(s_rx, buf, (size_t)n, pdMS_TO_TICKS(RX_STALL_MS)) != (size_t)n) {
                atomic_store(&s_overflow, true);
            }
            notify = true;
        }
        TickType_t now = xTaskGetTickCount();
        bool c = usb_serial_jtag_is_connected();
        if (c && gone && (int32_t)(now - holdoff_until) >= 0 &&
            now - gone_since >= pdMS_TO_TICKS(REATTACH_RESET_MS)) {
            /* The host is back after a long absence: start from a clean USB block. The link
             * stays "disconnected" (no sends) until the next round. */
            esp_err_t err = reset_block();
            /* A warning reaches the host's log in the next session (hostlog). */
            ESP_LOGW(TAG, "host back after %lu ms: USB block reset (%s)",
                     (unsigned long)((now - gone_since) * portTICK_PERIOD_MS), esp_err_to_name(err));
            holdoff_until = xTaskGetTickCount() + pdMS_TO_TICKS(RESET_HOLDOFF_MS);
            gone = false;
            continue;
        }
        if (c) {
            gone = false;
        } else if (!gone) {
            gone = true;
            gone_since = now;
        }
        bool confirmed = c || (now - gone_since) < pdMS_TO_TICKS(DISCONNECT_CONFIRM_MS);
        if (atomic_exchange(&s_connected, confirmed) && !confirmed) {
            atomic_store(&s_hangup, true);
            notify = true;
        }
        if (notify) {
            xTaskNotifyGive(atomic_load(&s_consumer));
        }
    }
}

esp_err_t usb_link_init(TaskHandle_t consumer)
{
    ESP_RETURN_ON_FALSE(consumer, ESP_ERR_INVALID_ARG, TAG, "consumer");
    s_rx = xStreamBufferCreate(RX_STREAM_SIZE, 1);
    ESP_RETURN_ON_FALSE(s_rx, ESP_ERR_NO_MEM, TAG, "stream buffer");
    pc_link_rx_init(&s_parser);

    /* Every boot starts from a clean USB block: a chip reset (RTS from the host, a crash, an
     * update) leaves the block as it was, including a stuck state (REATTACH_RESET_MS). */
    ESP_RETURN_ON_ERROR(reset_block(), TAG, "usb_serial_jtag");
    atomic_store(&s_connected, usb_serial_jtag_is_connected());
    atomic_store(&s_consumer, consumer);
    BaseType_t ok = xTaskCreate(rx_task, "usb_rx", 3072, NULL, 7, NULL);
    ESP_RETURN_ON_FALSE(ok == pdPASS, ESP_ERR_NO_MEM, TAG, "rx task");
    return ESP_OK;
}

void usb_link_reset(void)
{
    /* Not xStreamBufferReset(): it fails while the RX task is blocked sending into a full
     * buffer, and the previous mode's bytes would survive. Reading always works; bounded, a
     * host that keeps sending must not hold the reset. What the RX task still had in hand
     * arrives after this, and the parser resynchronises on it. */
    uint8_t sink[256];
    for (size_t drained = 0; drained < 4 * RX_STREAM_SIZE;) {
        size_t n = xStreamBufferReceive(s_rx, sink, sizeof(sink), 0);
        if (n == 0) {
            break;
        }
        drained += n;
    }
    pc_link_rx_init(&s_parser);
    atomic_store(&s_hangup, false);
    atomic_store(&s_woken, false);
    atomic_store(&s_overflow, false);
}

void usb_link_wake(void)
{
    atomic_store(&s_woken, true);
    TaskHandle_t c = atomic_load(&s_consumer);
    if (c) {
        xTaskNotifyGive(c);
    }
}

bool usb_link_connected(void)
{
    return atomic_load(&s_connected);
}

uint32_t usb_link_errors(void)
{
    return s_parser.errors;
}

usb_link_result_t usb_link_recv(TickType_t deadline, const pc_frame_t **frame)
{
    for (;;) {
        if (atomic_load(&s_hangup) || atomic_load(&s_overflow)) {
            return USB_LINK_HANGUP;
        }
        uint8_t b;
        while (xStreamBufferReceive(s_rx, &b, 1, 0) == 1) {
            if (pc_link_rx_byte(&s_parser, &s_frame, b)) {
                *frame = &s_frame;
                return USB_LINK_FRAME;
            }
        }
        if (atomic_exchange(&s_woken, false)) {
            return USB_LINK_WOKEN;
        }
        if (deadline == USB_LINK_FOREVER) {
            ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
            continue;
        }
        TickType_t now = xTaskGetTickCount();
        if ((int32_t)(deadline - now) <= 0) {
            return USB_LINK_TIMEOUT;
        }
        ulTaskNotifyTake(pdTRUE, deadline - now);
    }
}

esp_err_t usb_link_send(uint8_t kind, const uint8_t *payload, size_t len, TickType_t timeout)
{
    static uint8_t buf[PC_LINK_HEADER_LEN + PC_LINK_MAX_PAYLOAD];
    size_t n = pc_link_encode(kind, payload, len, buf, sizeof(buf));
    ESP_RETURN_ON_FALSE(n, ESP_ERR_INVALID_SIZE, TAG, "frame too large");
    TickType_t end = xTaskGetTickCount() + timeout;
    size_t off = 0;
    while (off < n) {
        if (!atomic_load(&s_connected)) {
            return ESP_ERR_INVALID_STATE;
        }
        TickType_t now = xTaskGetTickCount();
        if ((int32_t)(end - now) <= 0) {
            return ESP_ERR_TIMEOUT;
        }
        size_t c = n - off > TX_CHUNK ? TX_CHUNK : n - off;
        int w = usb_serial_jtag_write_bytes(buf + off, c, end - now);
        if (w > 0) {
            off += (size_t)w;
        }
    }
    return ESP_OK;
}
