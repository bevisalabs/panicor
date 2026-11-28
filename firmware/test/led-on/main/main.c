/* Bring-up test: LED permanently on, heartbeat on the USB console, no reboot.
 * Drives both the panicor board LED (BOARD_LED_GPIO, plain, active high) and the
 * addressable RGB LED of the Espressif DevKitC-1 boards (WS2812 on RGB_LED_GPIO).
 * Writes no flash data and no eFuses. */
#include <stdint.h>

#include "driver/gpio.h"
#include "driver/rmt_tx.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#if CONFIG_IDF_TARGET_ESP32C6
#define BOARD_LED_GPIO GPIO_NUM_23
#define RGB_LED_GPIO   GPIO_NUM_8
#elif CONFIG_IDF_TARGET_ESP32H2
#define BOARD_LED_GPIO GPIO_NUM_1
#define RGB_LED_GPIO   GPIO_NUM_8
#else
#error "unsupported target"
#endif

static const char *TAG = "led-on";

/* WS2812 at 10 MHz resolution: 0 = 0.3/0.9 us, 1 = 0.9/0.3 us, MSB first, GRB order. */
static esp_err_t rgb_set(uint8_t r, uint8_t g, uint8_t b)
{
    rmt_channel_handle_t ch = NULL;
    rmt_tx_channel_config_t cc = {
        .gpio_num = RGB_LED_GPIO,
        .clk_src = RMT_CLK_SRC_DEFAULT,
        .resolution_hz = 10 * 1000 * 1000,
        .mem_block_symbols = 48,
        .trans_queue_depth = 1,
    };
    esp_err_t err = rmt_new_tx_channel(&cc, &ch);
    if (err != ESP_OK) {
        return err;
    }
    rmt_encoder_handle_t enc = NULL;
    rmt_bytes_encoder_config_t ec = {
        .bit0 = {.level0 = 1, .duration0 = 3, .level1 = 0, .duration1 = 9},
        .bit1 = {.level0 = 1, .duration0 = 9, .level1 = 0, .duration1 = 3},
        .flags.msb_first = 1,
    };
    err = rmt_new_bytes_encoder(&ec, &enc);
    if (err == ESP_OK) {
        err = rmt_enable(ch);
    }
    if (err == ESP_OK) {
        const uint8_t grb[3] = {g, r, b};
        rmt_transmit_config_t tc = {.loop_count = 0};
        err = rmt_transmit(ch, enc, grb, sizeof(grb), &tc);
        if (err == ESP_OK) {
            err = rmt_tx_wait_all_done(ch, 100);
        }
    }
    /* The WS2812 latches the colour; the channel can stay as it is. */
    return err;
}

void app_main(void)
{
    gpio_config_t io = {.pin_bit_mask = 1ULL << BOARD_LED_GPIO, .mode = GPIO_MODE_OUTPUT};
    ESP_ERROR_CHECK(gpio_config(&io));
    ESP_ERROR_CHECK(gpio_set_level(BOARD_LED_GPIO, 1));

    esp_err_t err = rgb_set(32, 32, 32);
    ESP_LOGI(TAG, "GPIO%d high, RGB LED on GPIO%d: %s", BOARD_LED_GPIO, RGB_LED_GPIO, esp_err_to_name(err));

    for (uint32_t n = 0;; n++) {
        ESP_LOGI(TAG, "alive %lu s", (unsigned long)(n * 5));
        vTaskDelay(pdMS_TO_TICKS(5000));
    }
}
