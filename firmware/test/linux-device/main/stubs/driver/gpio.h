/* Minimal GPIO stand-in for the Linux build: board.h and the LED in app_main.c. */
#pragma once

#include <stdint.h>

#include "esp_err.h"

typedef int gpio_num_t;
typedef enum { GPIO_MODE_OUTPUT = 2 } gpio_mode_t;
typedef struct {
    uint64_t pin_bit_mask;
    gpio_mode_t mode;
} gpio_config_t;

#define GPIO_NUM_1 1
#define GPIO_NUM_2 2
#define GPIO_NUM_4 4
#define GPIO_NUM_5 5
#define GPIO_NUM_6 6
#define GPIO_NUM_7 7
#define GPIO_NUM_10 10
#define GPIO_NUM_11 11
#define GPIO_NUM_12 12
#define GPIO_NUM_13 13
#define GPIO_NUM_21 21
#define GPIO_NUM_38 38

static inline esp_err_t gpio_config(const gpio_config_t *c)
{
    (void)c;
    return ESP_OK;
}

static inline esp_err_t gpio_set_level(gpio_num_t n, uint32_t level)
{
    (void)n;
    (void)level;
    return ESP_OK;
}
