/* Device identity key (ECDSA P-256). One backend is compiled in, chosen in menuconfig:
 * keystore_ecdsa.c (eFuse key block + ECDSA peripheral, ESP32-H2, production) or
 * keystore_sw.c (NVS, development, linux target and the ESP32-C6 fallback). */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "esp_err.h"
#include "mbedtls/pk.h"

#define KS_PUBKEY_LEN 65 /* uncompressed SEC1: 0x04 || X || Y */
#define KS_SERIAL_LEN 6

/* Values of the INFO `backend` byte (docs/protocol.md section 3). */
enum { KS_BACKEND_SOFTWARE = 1, KS_BACKEND_ATECC608 = 2, KS_BACKEND_EFUSE_ECDSA = 3 };

esp_err_t ks_init(void);
uint8_t ks_backend(void);
bool ks_has_key(void);
/* True when ks_generate() on a device without a key writes something that cannot be undone
 * (eFuse burn). GENKEY then needs the host's explicit confirmation. */
bool ks_generate_irreversible(void);
void ks_serial(uint8_t out[KS_SERIAL_LEN]);

/* Software: generate and store a new key. ATECC608B: return the factory key (immutable). */
esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN]);

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN]);

/* Initialise `pk` (already mbedtls_pk_init'ed) as the private key for the TLS server. */
esp_err_t ks_tls_key(mbedtls_pk_context *pk);
