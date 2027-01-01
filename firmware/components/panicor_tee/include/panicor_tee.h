/* panicor's own TEE services (PLAN.md C46). The device identity key IK stays in its eFuse key
 * block (purpose ECDSA_KEY_P256); under ESP-TEE only the TEE can drive the ECDSA peripheral
 * with it. The TEE signs with IK only certificates whose subject key lives in the TEE: IK
 * itself (self-issued identity certificate), the current epoch key EK in the TEE's secure
 * storage, or ESP-TEE's attestation key. A compromised app can thus use IK neither for arbitrary signatures nor to certify
 * a key it knows. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

#define PANICOR_TEE_PUB_LEN 65   /* 0x04 || X || Y */
#define PANICOR_TEE_SIG_LEN 64   /* r || s */
#define PANICOR_TEE_TBS_MAX 1024
#define PANICOR_TEE_EK_ID "panicor_ek" /* TEE secure storage id of the epoch key */
/* Certificate names the TEE requires per key (CommonName prefixes, epoch.c writes them):
 * a key is only certified under its own name, so no certificate can present the epoch key
 * (which the app may sign with) as the attestation key. */
#define PANICOR_TEE_CN_DEVICE "panicor device "
#define PANICOR_TEE_CN_EPOCH "panicor epoch "
#define PANICOR_TEE_CN_ATTEST "panicor attestation "

/* App side (REE), through esp_tee_service_call. */
/* Once, first thing at start-up: installs panicor's TEE brownout handler (XMC flash reset
 * before the reset; WORKAROUND, PLAN.md C46 step 2b). Idempotent. */
esp_err_t panicor_tee_init(void);
/* Self-test builds only: runs the TEE brownout handler (resets the chip). */
esp_err_t panicor_tee_bod_test(void);
esp_err_t panicor_tee_ik_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN]);
/* Bootloader update and repair under the TEE (PLAN.md C46 step 6b): the TEE checks the
 * bootloader in the recovery slot (format, Secure Boot signature, never below the
 * anti-rollback eFuse, never older than a valid primary) and copies it over the primary, which
 * only the TEE may write. ESP_ERR_IMAGE_INVALID / ESP_ERR_INVALID_VERSION: refused, nothing
 * written; ESP_ERR_FLASH_OP_FAIL: the primary may be broken, the recovery copy boots. */
esp_err_t panicor_tee_bootloader_promote(void);
/* Secure version of the running TEE image (refuse TEE updates below it). */
esp_err_t panicor_tee_secure_version(uint32_t *out);
/* Public key of ESP-TEE's attestation key (created on first use), to be certified by IK. */
esp_err_t panicor_tee_att_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN]);
/* An ESP-TEE attestation token (JSON) for a 32-byte challenge, through the normal call
 * (ESP-IDF's own wrapper bypasses the app-side mutex). */
esp_err_t panicor_tee_att_token(const uint8_t challenge[32], uint8_t *buf, size_t cap, size_t *len);
/* IK's signature over SHA-256(tbs); ESP_ERR_NOT_ALLOWED unless the subject key is IK, the
 * TEE's EK or the attestation key AND the subject CommonName is that key's name (above);
 * ESP_ERR_INVALID_ARG if tbs is not a P-256 / ecdsa-with-SHA256 TBSCertificate. */
esp_err_t panicor_tee_ik_certify(const uint8_t *tbs, size_t len, uint8_t sig[PANICOR_TEE_SIG_LEN]);
