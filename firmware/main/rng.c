#include "rng.h"

#include "bootloader_random.h"
#include "esp_check.h"
#include "psa/crypto.h"

static const char *TAG = "rng";

esp_err_t rng_init(void)
{
    /* Entropy source on before anything consumes random numbers. Never disabled: the ADC is
     * not used for anything else. */
    bootloader_random_enable();
    psa_status_t st = psa_crypto_init();
    ESP_RETURN_ON_FALSE(st == PSA_SUCCESS, ESP_FAIL, TAG, "psa_crypto_init: %d", (int)st);
    return ESP_OK;
}

esp_err_t rng_fill(uint8_t *out, size_t len)
{
    return psa_generate_random(out, len) == PSA_SUCCESS ? ESP_OK : ESP_FAIL;
}
