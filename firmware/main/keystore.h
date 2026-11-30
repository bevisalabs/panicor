/* Device identity key IK (ECDSA P-256). One backend is compiled in, chosen in menuconfig:
 * keystore_ecdsa.c (eFuse key block + ECDSA peripheral, ESP32-H2, production) or
 * keystore_sw.c (NVS, development and the ESP32-C6 fallback). The linux target uses
 * test/linux-device/main/keystore_sim.c. PSA only (PLAN.md C32). */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "esp_err.h"
#include "pcrypto.h"

#define KS_PUBKEY_LEN PC_P256_PUB_LEN
#define KS_SERIAL_LEN 6

/* Values of the INFO `backend` byte (docs/protocol.md section 3); 2 is reserved (the
 * ATECC608B of the dropped ESP32-S3 design). */
enum { KS_BACKEND_SOFTWARE = 1, KS_BACKEND_EFUSE_ECDSA = 3 };

esp_err_t ks_init(void);
uint8_t ks_backend(void);
bool ks_has_key(void);
/* True when ks_generate() on a device without a key writes something that cannot be undone
 * (eFuse burn). GENKEY then needs the host's explicit confirmation. */
bool ks_generate_irreversible(void);
void ks_serial(uint8_t out[KS_SERIAL_LEN]);

/* A new key (software) or the burnt one (eFuse, never replaced). ESP_ERR_NOT_FOUND: the key
 * exists but its public key is not known on the device (see ks_adopt_public_key). */
esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN]);

/* The public key. ESP_ERR_NOT_FOUND as above. */
esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN]);

/* The ESP32-H2's ECDSA peripheral cannot export the public key of an eFuse key, and PSA has
 * no point arithmetic to recover it. After an NVS erase the host that knows it hands it back;
 * it is kept only if a fresh signature by the eFuse key verifies with it (PLAN.md C32,
 * option B). TO BE REPLACED on the ESP32-C5 (SOC_ECDSA_SUPPORT_EXPORT_PUBKEY): there
 * psa_export_public_key() reads it from the hardware. Other backends: ESP_ERR_INVALID_STATE. */
esp_err_t ks_adopt_public_key(const uint8_t pub[KS_PUBKEY_LEN]);

/* ECDSA P-256 signature over a SHA-256 hash by IK: raw r || s. */
esp_err_t ks_sign_hash(const uint8_t hash[32], uint8_t sig[PC_P256_SIG_LEN]);
