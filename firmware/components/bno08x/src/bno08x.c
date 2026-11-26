#include "bno08x.h"

#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "rom/ets_sys.h"

static const char *TAG = "bno08x";

#define XFER_MAX (SHTP_HEADER_LEN + SHTP_MAX_CARGO)

struct bno08x {
    bno08x_pins_t pins;
    spi_device_handle_t dev;
    SemaphoreHandle_t intn_sem;
    uint8_t tx_seq[6];
    /* DMA-capable scratch buffers */
    uint8_t *txbuf;
    uint8_t *rxbuf;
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

static bool wait_intn(bno08x_t *b, TickType_t timeout)
{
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

static esp_err_t spi_xfer(bno08x_t *b, const uint8_t *tx, uint8_t *rx, size_t len)
{
    spi_transaction_t t = {
        .length = len * 8,
        .tx_buffer = tx,
        .rx_buffer = rx,
    };
    return spi_device_polling_transmit(b->dev, &t);
}

esp_err_t bno08x_create(const bno08x_pins_t *p, bno08x_t **out)
{
    bno08x_t *b = calloc(1, sizeof(*b));
    ESP_RETURN_ON_FALSE(b, ESP_ERR_NO_MEM, TAG, "alloc");
    b->pins = *p;
    b->txbuf = heap_caps_calloc(1, XFER_MAX, MALLOC_CAP_DMA);
    b->rxbuf = heap_caps_calloc(1, XFER_MAX, MALLOC_CAP_DMA);
    b->intn_sem = xSemaphoreCreateBinary();
    ESP_RETURN_ON_FALSE(b->txbuf && b->rxbuf && b->intn_sem, ESP_ERR_NO_MEM, TAG, "alloc");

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
    };
    ESP_RETURN_ON_ERROR(gpio_config(&in), TAG, "gpio intn");
    esp_err_t err = gpio_install_isr_service(0);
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
        .max_transfer_sz = XFER_MAX,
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
    *out = b;
    return ESP_OK;
}

/* One SHTP transaction: optionally sends `tx` (a full packet) while receiving. */
static esp_err_t transfer(bno08x_t *b, const uint8_t *tx, size_t txlen, TickType_t timeout, shtp_header_t *hdr,
                          uint8_t *cargo, size_t cap, size_t *cargo_len)
{
    memset(hdr, 0, sizeof(*hdr));
    *cargo_len = 0;
    if (txlen) {
        gpio_set_level(b->pins.wake, 0); /* request: BNO asserts H_INTN when ready */
    }
    bool ready = wait_intn(b, timeout);
    if (!ready) {
        gpio_set_level(b->pins.wake, 1);
        return ESP_ERR_TIMEOUT;
    }
    memset(b->txbuf, 0, XFER_MAX);
    if (txlen) {
        memcpy(b->txbuf, tx, txlen);
    }
    gpio_set_level(b->pins.cs, 0);
    ets_delay_us(1);
    gpio_set_level(b->pins.wake, 1);

    esp_err_t err = spi_xfer(b, b->txbuf, b->rxbuf, SHTP_HEADER_LEN);
    if (err == ESP_OK && !shtp_parse_header(b->rxbuf, hdr)) {
        err = ESP_ERR_INVALID_RESPONSE;
    }
    if (err == ESP_OK) {
        size_t rxlen = hdr->length >= SHTP_HEADER_LEN ? hdr->length : 0;
        size_t total = rxlen > txlen ? rxlen : txlen;
        /* SHTP allows reading a packet partially: the sensor resends the remainder as a
         * continuation, so capping at XFER_MAX is safe. */
        if (total > XFER_MAX) {
            total = XFER_MAX;
        }
        if (total > SHTP_HEADER_LEN) {
            err = spi_xfer(b, b->txbuf + SHTP_HEADER_LEN, b->rxbuf + SHTP_HEADER_LEN, total - SHTP_HEADER_LEN);
        }
        if (err == ESP_OK && rxlen > SHTP_HEADER_LEN) {
            size_t n = (rxlen < total ? rxlen : total) - SHTP_HEADER_LEN;
            if (n > cap) {
                n = cap;
            }
            memcpy(cargo, b->rxbuf + SHTP_HEADER_LEN, n);
            *cargo_len = n;
        }
    }
    gpio_set_level(b->pins.cs, 1);
    return err;
}

esp_err_t bno08x_read(bno08x_t *b, TickType_t timeout, shtp_header_t *hdr, uint8_t *cargo, size_t cap,
                      size_t *cargo_len)
{
    return transfer(b, NULL, 0, timeout, hdr, cargo, cap, cargo_len);
}

static esp_err_t send(bno08x_t *b, uint8_t channel, const uint8_t *cargo, size_t len)
{
    uint8_t pkt[SHTP_HEADER_LEN + 32];
    size_t n = shtp_build(channel, b->tx_seq[channel]++, cargo, len, pkt, sizeof(pkt));
    ESP_RETURN_ON_FALSE(n, ESP_ERR_INVALID_SIZE, TAG, "packet too large");
    shtp_header_t hdr;
    uint8_t scratch[64];
    size_t got;
    /* Whatever arrives during the write is dropped (only used during setup). */
    return transfer(b, pkt, n, pdMS_TO_TICKS(200), &hdr, scratch, sizeof(scratch), &got);
}

/* Read and drop pending packets until H_INTN stays high for 20 ms (at most 64 packets): old
 * messages, e.g. the "reset complete" from power-up, must not be taken for the answer to a
 * software reset. */
static void drain(bno08x_t *b)
{
    shtp_header_t hdr;
    uint8_t cargo[64];
    size_t len;
    for (int i = 0; i < 64; i++) {
        if (bno08x_read(b, pdMS_TO_TICKS(20), &hdr, cargo, sizeof(cargo), &len) == ESP_ERR_TIMEOUT) {
            return;
        }
    }
}

static esp_err_t exec_cmd(bno08x_t *b, uint8_t cmd)
{
    return send(b, SHTP_CH_EXECUTABLE, &cmd, 1);
}

esp_err_t bno08x_standby(bno08x_t *b)
{
    if (b->pins.rst != GPIO_NUM_NC) {
        gpio_set_level(b->pins.rst, 0);
        return ESP_OK;
    }
    drain(b);
    return exec_cmd(b, SHTP_EXEC_CMD_SLEEP);
}

esp_err_t bno08x_reset(bno08x_t *b, bno08x_product_id_t *id)
{
    gpio_set_level(b->pins.wake, 1);
    if (b->pins.rst != GPIO_NUM_NC) {
        memset(b->tx_seq, 0, sizeof(b->tx_seq));
        gpio_set_level(b->pins.rst, 0);
        vTaskDelay(pdMS_TO_TICKS(10));
        gpio_set_level(b->pins.rst, 1);
    } else {
        drain(b);
        /* WAKE also wakes a sleeping hub; it is high again once the command is sent, so
         * PS0 is high through the reset (SPI strap). */
        ESP_RETURN_ON_ERROR(exec_cmd(b, SHTP_EXEC_CMD_RESET), TAG, "reset command");
        memset(b->tx_seq, 0, sizeof(b->tx_seq));
    }

    /* Advertisement, reset complete (ch 1), unsolicited init (ch 2). First H_INTN after
     * about 94 ms per datasheet. */
    bool reset_seen = false;
    shtp_header_t hdr;
    uint8_t cargo[SHTP_MAX_CARGO];
    size_t len;
    TickType_t end = xTaskGetTickCount() + pdMS_TO_TICKS(1500);
    while (!reset_seen && xTaskGetTickCount() < end) {
        if (bno08x_read(b, pdMS_TO_TICKS(300), &hdr, cargo, sizeof(cargo), &len) != ESP_OK) {
            continue;
        }
        if (hdr.channel == SHTP_CH_EXECUTABLE && len >= 1 && cargo[0] == SHTP_EXEC_RESET_COMPLETE) {
            reset_seen = true;
        }
    }
    ESP_RETURN_ON_FALSE(reset_seen, ESP_ERR_TIMEOUT, TAG, "no reset-complete from sensor");

    uint8_t req[2] = {SH2_PRODUCT_ID_REQUEST, 0};
    ESP_RETURN_ON_ERROR(send(b, SHTP_CH_CONTROL, req, sizeof(req)), TAG, "product id request");
    end = xTaskGetTickCount() + pdMS_TO_TICKS(500);
    while (xTaskGetTickCount() < end) {
        if (bno08x_read(b, pdMS_TO_TICKS(100), &hdr, cargo, sizeof(cargo), &len) != ESP_OK) {
            continue;
        }
        if (hdr.channel == SHTP_CH_CONTROL && len >= 16 && cargo[0] == SH2_PRODUCT_ID_RESPONSE) {
            id->reset_cause = cargo[1];
            id->sw_major = cargo[2];
            id->sw_minor = cargo[3];
            id->sw_part = cargo[4] | (cargo[5] << 8) | (cargo[6] << 16) | ((uint32_t)cargo[7] << 24);
            id->sw_build = cargo[8] | (cargo[9] << 8) | (cargo[10] << 16) | ((uint32_t)cargo[11] << 24);
            id->sw_patch = (uint16_t)(cargo[12] | (cargo[13] << 8));
            return ESP_OK;
        }
    }
    ESP_LOGE(TAG, "no product id response");
    return ESP_ERR_TIMEOUT;
}

esp_err_t bno08x_enable_report(bno08x_t *b, uint8_t report_id, uint32_t interval_us)
{
    uint8_t cmd[17];
    sh2_set_feature(report_id, interval_us, cmd);
    return send(b, SHTP_CH_CONTROL, cmd, sizeof(cmd));
}
