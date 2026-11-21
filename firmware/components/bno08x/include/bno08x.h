/* BNO085 over SPI (mode 3, <= 3 MHz) with H_INTN, NRST and PS0/WAKE.
 * Strapping for SPI: PS1 = PS0/WAKE = high from before reset until the first H_INTN. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "bno08x_proto.h"
#include "driver/gpio.h"
#include "driver/spi_master.h"
#include "esp_err.h"
#include "freertos/FreeRTOS.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    spi_host_device_t host;
    gpio_num_t sck, mosi, miso, cs;
    gpio_num_t intn, rst, wake;
    gpio_num_t bootn; /* GPIO_NUM_NC if only pulled up */
    int clock_hz;
} bno08x_pins_t;

typedef struct {
    uint8_t reset_cause;
    uint8_t sw_major, sw_minor;
    uint32_t sw_part, sw_build;
    uint16_t sw_patch;
} bno08x_product_id_t;

typedef struct bno08x bno08x_t;

esp_err_t bno08x_create(const bno08x_pins_t *pins, bno08x_t **out);

/* Hardware reset, wait for "reset complete", read the product ID. */
esp_err_t bno08x_reset(bno08x_t *b, bno08x_product_id_t *id);

/* Enable an input report at the given interval. Packets received meanwhile are dropped. */
esp_err_t bno08x_enable_report(bno08x_t *b, uint8_t report_id, uint32_t interval_us);

/* Wait up to `timeout` for H_INTN and read one packet. On ESP_OK, `hdr` and `cargo` hold
 * it (cargo truncated to `cap`; `*cargo_len` is the stored length). ESP_ERR_TIMEOUT when
 * the sensor did not signal. */
esp_err_t bno08x_read(bno08x_t *b, TickType_t timeout, shtp_header_t *hdr, uint8_t *cargo, size_t cap,
                      size_t *cargo_len);

#ifdef __cplusplus
}
#endif
