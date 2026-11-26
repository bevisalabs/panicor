/* Random numbers for mbedTLS.
 *
 * The radio is never enabled, so the hardware RNG is fed from the SAR ADC noise source
 * (bootloader_random_enable) for the whole run time; see the ESP32-H2 / ESP32-C6 TRM, "Random Number
 * Generator". mbedTLS draws through PSA (psa_crypto_init seeds its DRBG from the same RNG). */
#pragma once

#include <stddef.h>

#include "esp_err.h"

esp_err_t rng_init(void);

/* mbedTLS f_rng signature; `ctx` is ignored. */
int rng_mbedtls(void *ctx, unsigned char *out, size_t len);
