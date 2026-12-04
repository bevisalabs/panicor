/* ESP32 port of the BNO08x driver: GPIOs, SPI, H_INTN interrupt and time for the portable
 * protocol core (bno08x_core.c). */
#include "bno08x.h"

#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "hal/spi_ll.h"
#include "soc/soc_caps.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "rom/ets_sys.h"

static const char *TAG = "bno08x";

struct bno08x {
    bno08x_pins_t pins;
    spi_device_handle_t dev;
    SemaphoreHandle_t intn_sem;
    bnoc_t core;
};

static void IRAM_ATTR intn_isr(void *arg)
{
    bno08x_t *b = arg;
    BaseType_t woken = pdFALSE;
    xSemaphoreGiveFromISR(b->intn_sem, &woken);
    if (woken) {
        portYIELD_FROM_ISR();
    }
}

static void io_cs(void *ctx, int level)
{
    gpio_set_level(((bno08x_t *)ctx)->pins.cs, (uint32_t)level);
}

static void io_wake(void *ctx, int level)
{
    gpio_set_level(((bno08x_t *)ctx)->pins.wake, (uint32_t)level);
}

static void io_rst(void *ctx, int level)
{
    gpio_set_level(((bno08x_t *)ctx)->pins.rst, (uint32_t)level);
}

static bool io_wait_intn(void *ctx, uint32_t timeout_ms)
{
    bno08x_t *b = ctx;
    TickType_t timeout = pdMS_TO_TICKS(timeout_ms);
    TickType_t start = xTaskGetTickCount();
    for (;;) {
        if (gpio_get_level(b->pins.intn) == 0) {
            return true;
        }
        TickType_t elapsed = xTaskGetTickCount() - start;
        if (elapsed >= timeout) {
            return false;
        }
        /* A stale semaphore only causes another level check. */
        xSemaphoreTake(b->intn_sem, timeout - elapsed);
    }
}

static int io_xfer(void *ctx, const uint8_t *tx, uint8_t *rx, size_t len)
{
    spi_transaction_t t = {
        .length = len * 8,
        .tx_buffer = tx,
        .rx_buffer = rx,
    };
    return spi_device_polling_transmit(((bno08x_t *)ctx)->dev, &t) == ESP_OK ? 0 : -1;
}

static void io_delay_us(void *ctx, uint32_t us)
{
    (void)ctx;
    ets_delay_us(us);
}

static void io_delay_ms(void *ctx, uint32_t ms)
{
    (void)ctx;
    vTaskDelay(pdMS_TO_TICKS(ms) ? pdMS_TO_TICKS(ms) : 1);
}

static uint32_t io_now_ms(void *ctx)
{
    (void)ctx;
    return (uint32_t)(xTaskGetTickCount() * portTICK_PERIOD_MS);
}

static esp_err_t to_esp(int r)
{
    switch (r) {
    case BNOC_OK: return ESP_OK;
    case BNOC_TIMEOUT: return ESP_ERR_TIMEOUT;
    case BNOC_BAD_RESPONSE: return ESP_ERR_INVALID_RESPONSE;
    case BNOC_TOO_LARGE: return ESP_ERR_INVALID_SIZE;
    default: return ESP_FAIL;
    }
}

esp_err_t bno08x_create(const bno08x_pins_t *p, bno08x_t **out)
{
    bno08x_t *b = calloc(1, sizeof(*b));
    ESP_RETURN_ON_FALSE(b, ESP_ERR_NO_MEM, TAG, "alloc");
    b->pins = *p;
    b->core.txbuf = heap_caps_calloc(1, BNOC_XFER_MAX, MALLOC_CAP_DMA);
    b->core.rxbuf = heap_caps_calloc(1, BNOC_XFER_MAX, MALLOC_CAP_DMA);
    b->intn_sem = xSemaphoreCreateBinary();
    ESP_RETURN_ON_FALSE(b->core.txbuf && b->core.rxbuf && b->intn_sem, ESP_ERR_NO_MEM, TAG, "alloc");
    b->core.io = (bnoc_io_t){
        .ctx = b,
        .cs = io_cs,
        .wake = io_wake,
        .rst = p->rst != GPIO_NUM_NC ? io_rst : NULL,
        .wait_intn = io_wait_intn,
        .xfer = io_xfer,
        .delay_us = io_delay_us,
        .delay_ms = io_delay_ms,
        .now_ms = io_now_ms,
    };

    /* WAKE (PS0) and CS high before anything else: PS0 must be high through reset. */
    gpio_config_t outs = {
        .pin_bit_mask = (1ULL << p->cs) | (1ULL << p->wake) | (p->rst != GPIO_NUM_NC ? 1ULL << p->rst : 0),
        .mode = GPIO_MODE_OUTPUT,
    };
    gpio_set_level(p->cs, 1);
    gpio_set_level(p->wake, 1);
    if (p->rst != GPIO_NUM_NC) {
        gpio_set_level(p->rst, 0);
    }
    ESP_RETURN_ON_ERROR(gpio_config(&outs), TAG, "gpio out");
    if (p->bootn != GPIO_NUM_NC) {
        gpio_set_level(p->bootn, 1);
        gpio_config_t bc = {.pin_bit_mask = 1ULL << p->bootn, .mode = GPIO_MODE_OUTPUT};
        ESP_RETURN_ON_ERROR(gpio_config(&bc), TAG, "gpio bootn");
    }
    gpio_config_t in = {
        .pin_bit_mask = 1ULL << p->intn,
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
        .intr_type = GPIO_INTR_NEGEDGE,
#if SOC_GPIO_SUPPORT_PIN_HYS_FILTER
        .hys_ctrl_mode = GPIO_HYS_SOFT_ENABLE, /* input hysteresis against glitches */
#endif
    };
    ESP_RETURN_ON_ERROR(gpio_config(&in), TAG, "gpio intn");
    /* IRAM dispatcher (intn_isr is IRAM_ATTR too). WORKAROUND for ESP-TEE, which delivers app
     * interrupts even while they are masked for a flash write: a handler in flash would then
     * run with the cache off (docs/ESP32-C5-TEE-KB.md 9b). Keep when fixed upstream: harmless. */
    esp_err_t err = gpio_install_isr_service(ESP_INTR_FLAG_IRAM);
    if (err != ESP_OK && err != ESP_ERR_INVALID_STATE) {
        return err;
    }
    ESP_RETURN_ON_ERROR(gpio_isr_handler_add(p->intn, intn_isr, b), TAG, "isr");

    spi_bus_config_t bus = {
        .sclk_io_num = p->sck,
        .mosi_io_num = p->mosi,
        .miso_io_num = p->miso,
        .quadwp_io_num = -1,
        .quadhd_io_num = -1,
        .max_transfer_sz = BNOC_XFER_MAX,
    };
    ESP_RETURN_ON_ERROR(spi_bus_initialize(p->host, &bus, SPI_DMA_CH_AUTO), TAG, "spi bus");
    spi_device_interface_config_t dc = {
        .mode = 3, /* CPOL = 1, CPHA = 1 */
        .clock_speed_hz = p->clock_hz,
        .spics_io_num = -1, /* CS is driven manually across header + body */
        .queue_size = 1,
        .cs_ena_pretrans = 0,
    };
    ESP_RETURN_ON_ERROR(spi_bus_add_device(p->host, &dc, &b->dev), TAG, "spi dev");
    /* The driver only uses polling transfers (spi_device_polling_transmit), which read the raw
     * transfer-done flag. ESP-IDF's spi_hal_init sets that flag on purpose and keeps the SPI
     * interrupt "disabled" by routing it to the invalid CPU line; under ESP-TEE that line is
     * still handed to the app, so an asserted SPI source livelocks every longer TEE call
     * (PLAN.md C46, docs/ESP32-C5-TEE-KB.md). Keep the peripheral from asserting it at all. */
    spi_dev_t *hw = SPI_LL_GET_HW(p->host);
    if (hw != NULL) {
        spi_ll_disable_int(hw);
        spi_ll_clear_int_stat(hw);
    }
    *out = b;
    return ESP_OK;
}

esp_err_t bno08x_read(bno08x_t *b, TickType_t timeout, shtp_header_t *hdr, uint8_t *cargo, size_t cap,
                      size_t *cargo_len)
{
    return to_esp(bnoc_read(&b->core, (uint32_t)(timeout * portTICK_PERIOD_MS), hdr, cargo, cap, cargo_len));
}

esp_err_t bno08x_reset(bno08x_t *b, bno08x_product_id_t *id)
{
    esp_err_t err = to_esp(bnoc_reset(&b->core, id));
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "reset failed: %s", esp_err_to_name(err));
    }
    return err;
}

esp_err_t bno08x_standby(bno08x_t *b)
{
    return to_esp(bnoc_standby(&b->core));
}

esp_err_t bno08x_enable_report(bno08x_t *b, uint8_t report_id, uint32_t interval_us)
{
    return to_esp(bnoc_enable_report(&b->core, report_id, interval_us));
}

esp_err_t bno08x_frs_read(bno08x_t *b, uint16_t type, uint32_t *words, size_t cap, size_t *n)
{
    return to_esp(bnoc_frs_read(&b->core, type, words, cap, n));
}

esp_err_t bno08x_frs_write(bno08x_t *b, uint16_t type, const uint32_t *words, size_t n)
{
    return to_esp(bnoc_frs_write(&b->core, type, words, n));
}

int bno08x_frs_status(bno08x_t *b)
{
    return b->core.last_frs_status;
}
