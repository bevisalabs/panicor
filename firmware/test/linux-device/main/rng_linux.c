/* rng.h for the Linux build: mbedTLS/PSA seed from the OS entropy source. */
#include "rng.h"

#include "esp_check.h"
#include "psa/crypto.h"

static const char *TAG = "rng";

esp_err_t rng_init(void)
{
    psa_status_t st = psa_crypto_init();
    ESP_RETURN_ON_FALSE(st == PSA_SUCCESS, ESP_FAIL, TAG, "psa_crypto_init: %d", (int)st);
    return ESP_OK;
}

esp_err_t rng_fill(uint8_t *out, size_t len)
{
    return psa_generate_random(out, len) == PSA_SUCCESS ? ESP_OK : ESP_FAIL;
}
