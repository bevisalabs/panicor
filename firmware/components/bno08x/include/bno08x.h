/* BNO085 over SPI (mode 3, <= 3 MHz) with H_INTN, PS0/WAKE and optionally NRST.
 * Strapping for SPI: PS1 = PS0/WAKE = high from before reset until the first H_INTN.
 * Without an NRST pin (`rst` = GPIO_NUM_NC, the panicor PCB: NRST is on the ESP32 reset) the
 * sensor is reset with the SHTP command and put to sleep between runs. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "bno08x_core.h"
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
    gpio_num_t intn, wake;
    gpio_num_t rst;   /* GPIO_NUM_NC: software reset only */
    gpio_num_t bootn; /* GPIO_NUM_NC if only pulled up */
    int clock_hz;
} bno08x_pins_t;


typedef struct bno08x bno08x_t;

esp_err_t bno08x_create(const bno08x_pins_t *pins, bno08x_t **out);

/* Reset (NRST pulse, or the SHTP reset command without NRST), wait for "reset complete",
 * read the product ID. */
esp_err_t bno08x_reset(bno08x_t *b, bno08x_product_id_t *id);

/* Stop the sensor until the next bno08x_reset(): NRST held low, or the SHTP sleep command
 * without NRST. */
esp_err_t bno08x_standby(bno08x_t *b);

/* Enable an input report at the given interval. Packets received meanwhile are dropped. */
esp_err_t bno08x_enable_report(bno08x_t *b, uint8_t report_id, uint32_t interval_us);

/* Read FRS record `type` (bnoc_frs_read); ESP_OK with `*n` words, 0 = empty. */
esp_err_t bno08x_frs_read(bno08x_t *b, uint16_t type, uint32_t *words, size_t cap, size_t *n);

/* Write FRS record `type` (bnoc_frs_write); effective after the next bno08x_reset(). */
esp_err_t bno08x_frs_write(bno08x_t *b, uint16_t type, const uint32_t *words, size_t n);

/* The last FRS write response status the sensor sent (-1: none). */
int bno08x_frs_status(bno08x_t *b);

/* Wait up to `timeout` for H_INTN and read one packet. On ESP_OK, `hdr` and `cargo` hold
 * it (cargo truncated to `cap`; `*cargo_len` is the stored length). ESP_ERR_TIMEOUT when
 * the sensor did not signal. */
esp_err_t bno08x_read(bno08x_t *b, TickType_t timeout, shtp_header_t *hdr, uint8_t *cargo, size_t cap,
                      size_t *cargo_len);

#ifdef __cplusplus
}
#endif
