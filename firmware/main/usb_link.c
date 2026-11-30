#include "usb_link.h"

#include <stdatomic.h>
#include <string.h>

#include "driver/usb_serial_jtag.h"
#include "hal/usb_serial_jtag_ll.h"
#include "esp_check.h"
#include "esp_log.h"
#include "freertos/stream_buffer.h"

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

static StreamBufferHandle_t s_rx;
/* NULL until usb_link_init(): wakes before that (e.g. a tamper latch at boot) are dropped;
 * the consumer resets the link state before its first receive anyway. */
static _Atomic(TaskHandle_t) s_consumer;
static atomic_bool s_connected;
static atomic_bool s_hangup;
static atomic_bool s_woken;
static atomic_bool s_overflow;

#if CONFIG_PANICOR_USB_DIAG
static atomic_uint s_rx_bytes, s_tx_bytes, s_tx_fail;

/* Every 5 s, and on every connection change: what the USB path looks like from inside. */
static void diag(bool c, bool changed)
{
    static TickType_t next;
    TickType_t now = xTaskGetTickCount();
    if (!changed && (int32_t)(now - next) < 0) {
        return;
    }
    next = now + pdMS_TO_TICKS(5000);
    ESP_LOGW(TAG, "diag%s: sof=%d link=%d rx=%u tx=%u txfail=%u stream=%u hangup=%d ovf=%d rxfifo=%d txwr=%d raw=0x%lx ena=0x%lx",
             changed ? " (change)" : "", c, atomic_load(&s_connected), atomic_load(&s_rx_bytes),
             atomic_load(&s_tx_bytes), atomic_load(&s_tx_fail), (unsigned)xStreamBufferBytesAvailable(s_rx),
             atomic_load(&s_hangup), atomic_load(&s_overflow), usb_serial_jtag_ll_rxfifo_data_available(),
             usb_serial_jtag_ll_txfifo_writable(), (unsigned long)usb_serial_jtag_ll_get_intraw_mask(),
             (unsigned long)usb_serial_jtag_ll_get_intr_ena_status());
}
#endif

static pc_link_rx_t s_parser;
static pc_frame_t s_frame;

/* Moves received bytes into the stream buffer and watches the USB connection. */
static void rx_task(void *arg)
{
    (void)arg;
    static uint8_t buf[RX_CHUNK];
    for (;;) {
        int n = usb_serial_jtag_read_bytes(buf, sizeof(buf), pdMS_TO_TICKS(RX_POLL_MS));
        bool notify = false;
#if CONFIG_PANICOR_USB_DIAG
        if (n > 0) {
            atomic_fetch_add(&s_rx_bytes, (unsigned)n);
        }
#endif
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
        static TickType_t gone_since;
        static bool gone;
        bool c = usb_serial_jtag_is_connected();
#if CONFIG_PANICOR_USB_DIAG
        static bool last_c;
        diag(c, c != last_c);
        last_c = c;
#endif
        if (c) {
            gone = false;
        } else if (!gone) {
            gone = true;
            gone_since = xTaskGetTickCount();
        }
        bool confirmed = c || (xTaskGetTickCount() - gone_since) < pdMS_TO_TICKS(DISCONNECT_CONFIRM_MS);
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

    usb_serial_jtag_driver_config_t cfg = {.tx_buffer_size = DRIVER_BUF_SIZE, .rx_buffer_size = DRIVER_RX_BUF_SIZE};
    ESP_RETURN_ON_ERROR(usb_serial_jtag_driver_install(&cfg), TAG, "usb_serial_jtag");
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
#if CONFIG_PANICOR_USB_DIAG
        if (w > 0) {
            atomic_fetch_add(&s_tx_bytes, (unsigned)w);
        } else {
            atomic_fetch_add(&s_tx_fail, 1);
        }
#endif
    }
    return ESP_OK;
}
