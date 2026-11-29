/* Small PSA helpers shared by the firmware (PLAN.md C32: ESP-IDF 6, mbedTLS 4, PSA only). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"
#include "psa/crypto.h"

#define PC_P256_PUB_LEN 65 /* uncompressed SEC1: 0x04 || X || Y */
#define PC_P256_SIG_LEN 64 /* raw r || s, as PSA signs */
#define PC_P256_DER_MAX 72 /* ECDSA-Sig-Value DER, at most */

/* SHA-256 over `len` bytes. */
esp_err_t pc_sha256(const void *data, size_t len, uint8_t out[32]);

/* ECDSA P-256 / SHA-256 verification of a raw signature over `hash` with the public key
 * `pub`: ESP_OK only if it verifies. */
esp_err_t pc_p256_verify(const uint8_t pub[PC_P256_PUB_LEN], const uint8_t hash[32], const uint8_t sig[PC_P256_SIG_LEN]);

/* Raw r || s to DER (ECDSA-Sig-Value); returns the length, 0 on error. */
size_t pc_p256_sig_to_der(const uint8_t raw[PC_P256_SIG_LEN], uint8_t *der, size_t cap);

/* Attributes of a volatile P-256 key pair for ECDSA / SHA-256 (`exportable`: the private
 * key may be exported, for storing it). */
void pc_p256_attributes(psa_key_attributes_t *a, bool exportable);
