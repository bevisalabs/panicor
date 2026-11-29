/* Random numbers (PSA).
 *
 * The radio is never enabled, so the hardware RNG is fed from the SAR ADC noise source
 * (bootloader_random_enable) for the whole run time; see the ESP32-H2 / ESP32-C6 TRM, "Random Number
 * Generator". PSA (psa_crypto_init) seeds its DRBG from the same RNG. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

/* Entropy source on, then psa_crypto_init(): before anything else uses crypto. */
esp_err_t rng_init(void);

/* `len` random bytes from PSA. */
esp_err_t rng_fill(uint8_t *out, size_t len);
