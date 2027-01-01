/* Device identity and trust epoch (PLAN.md C14).
 *
 * IK (identity key, eFuse or software keystore) is the device's permanent identity. Its
 * certificate comes from the project CA, or the device issues it itself (no CA). At every
 * COMMIT the device creates a new epoch key EK, issues the EK certificate with IK and resets
 * the counters. EK is the TLS key; the host pins IK and EK, so erasing NVS (losing EK)
 * destroys the trust until the device is enrolled again.
 *
 * Certificate profiles (shared with host/crates/panicor-pki, names byte for byte):
 *   IK: "O=panicor, CN=panicor device <id16>", CA:TRUE pathLen 0, keyCertSign+digitalSignature,
 *       nameConstraints permitted DNS <id16>.dev.panicor.invalid
 *   EK: "O=panicor, CN=panicor epoch <id16>", issuer = IK, CA:FALSE, digitalSignature,
 *       EKU serverAuth, SAN DNS <id16>.dev.panicor.invalid
 * id16 = first 8 bytes (hex) of SHA-256 of the IK public key (65-byte uncompressed point). */
#pragma once

#include <stdint.h>

#include "esp_err.h"
#include "mbedtls/pk.h"
#include "mbedtls/x509_crt.h"

/* SHA-256 of the IK public key. */
esp_err_t epoch_identity(uint8_t id[32]);

/* Issue and store the IK certificate, self-signed (no project CA). */
esp_err_t epoch_self_issue_identity(void);

/* New epoch: EK, EK certificate (issued by IK), counters reset. */
esp_err_t epoch_create(void);

/* The certificate of ESP-TEE's attestation key, issued by IK (PLAN.md C46): from NVS, or
 * issued now when missing. ESP_ERR_NOT_SUPPORTED without ESP-TEE. */
esp_err_t epoch_attest_cert(uint8_t *der, size_t cap, size_t *len);

/* TLS identity: certificate chain [EK, IK] and the EK private key. `chain` and `key` must be
 * initialised by the caller. */
esp_err_t epoch_tls_identity(mbedtls_x509_crt *chain, mbedtls_pk_context *key);

/* Parse a certificate that may carry the name-constraints extension (mbedTLS does not
 * support it and would refuse the critical extension). Appends to `chain`. */
int epoch_parse_cert(mbedtls_x509_crt *chain, const uint8_t *der, size_t len);
