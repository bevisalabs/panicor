#include "usb_link.h"

#include <stdatomic.h>
#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "freertos/stream_buffer.h"
#include "tinyusb.h"
#include "tusb_cdc_acm.h"

static const char *TAG = "usb";

#define RX_STREAM_SIZE 4096
#define ITF TINYUSB_CDC_ACM_0

static StreamBufferHandle_t s_rx;
static TaskHandle_t s_consumer;
static atomic_bool s_dtr;
static atomic_bool s_hangup;
static atomic_bool s_woken;
static atomic_bool s_overflow;

static pc_link_rx_t s_parser;
static pc_frame_t s_frame;

static void on_rx(int itf, cdcacm_event_t *event)
{
    (void)event;
    uint8_t buf[CONFIG_TINYUSB_CDC_RX_BUFSIZE];
    size_t n = 0;
    while (tinyusb_cdcacm_read((tinyusb_cdcacm_itf_t)itf, buf, sizeof(buf), &n) == ESP_OK && n > 0) {
        if (xStreamBufferSend(s_rx, buf, n, 0) != n) {
            /* The consumer is far behind: the byte stream is no longer trustworthy. */
            atomic_store(&s_overflow, true);
        }
    }
    xTaskNotifyGive(s_consumer);
}

static void on_line_state(int itf, cdcacm_event_t *event)
{
    (void)itf;
    bool dtr = event->line_state_changed_data.dtr;
    bool was = atomic_exchange(&s_dtr, dtr);
    if (was && !dtr) {
        atomic_store(&s_hangup, true);
    }
    xTaskNotifyGive(s_consumer);
}

esp_err_t usb_link_init(TaskHandle_t consumer)
{
    s_consumer = consumer;
    s_rx = xStreamBufferCreate(RX_STREAM_SIZE, 1);
    ESP_RETURN_ON_FALSE(s_rx, ESP_ERR_NO_MEM, TAG, "stream buffer");
    pc_link_rx_init(&s_parser);

    /* Device descriptor and strings come from Kconfig (sdkconfig.defaults). */
    const tinyusb_config_t tusb = {0};
    ESP_RETURN_ON_ERROR(tinyusb_driver_install(&tusb), TAG, "tinyusb");
    const tinyusb_config_cdcacm_t acm = {
        .usb_dev = TINYUSB_USBDEV_0,
        .cdc_port = ITF,
        .callback_rx = on_rx,
        .callback_line_state_changed = on_line_state,
    };
    ESP_RETURN_ON_ERROR(tusb_cdc_acm_init(&acm), TAG, "cdc");
    return ESP_OK;
}

void usb_link_reset(void)
{
    xStreamBufferReset(s_rx);
    pc_link_rx_init(&s_parser);
    atomic_store(&s_hangup, false);
    atomic_store(&s_woken, false);
    atomic_store(&s_overflow, false);
}

void usb_link_wake(void)
{
    atomic_store(&s_woken, true);
    xTaskNotifyGive(s_consumer);
}

bool usb_link_connected(void)
{
    return atomic_load(&s_dtr);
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
        if (!atomic_load(&s_dtr)) {
            return ESP_ERR_INVALID_STATE;
        }
        off += tinyusb_cdcacm_write_queue(ITF, buf + off, n - off);
        TickType_t now = xTaskGetTickCount();
        if ((int32_t)(end - now) <= 0) {
            return ESP_ERR_TIMEOUT;
        }
        esp_err_t err = tinyusb_cdcacm_write_flush(ITF, end - now);
        if (err != ESP_OK && err != ESP_ERR_TIMEOUT) {
            return err;
        }
    }
    return ESP_OK;
}
