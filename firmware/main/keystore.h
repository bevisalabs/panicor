/* Device identity key IK (ECDSA P-256). One backend is compiled in, chosen in menuconfig:
 * keystore_ecdsa.c (eFuse key block + ECDSA peripheral, ESP32-C5, production) or
 * keystore_sw.c (NVS, development). The linux target uses
 * test/linux-device/main/keystore_sim.c. PSA only (PLAN.md C32). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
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

/* A new key (software) or the burnt one (eFuse, never replaced). */
esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN]);

/* The public key (eFuse backend: exported by the ECDSA peripheral). */
esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN]);

/* IK's ECDSA P-256 signature (raw r || s) over SHA-256 of a TBSCertificate. IK signs nothing
 * else. With ESP-TEE (keystore_tee.c) the TEE signs only a certificate for IK itself or for
 * the epoch key in its secure storage (PLAN.md C46). */
esp_err_t ks_certify(const uint8_t *tbs, size_t len, uint8_t sig[PC_P256_SIG_LEN]);
