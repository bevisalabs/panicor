/* panicor's own TEE services (PLAN.md C46). The device identity key IK stays in its eFuse key
 * block (purpose ECDSA_KEY_P256); under ESP-TEE only the TEE can drive the ECDSA peripheral
 * with it. The TEE signs with IK only certificates whose subject key lives in the TEE: IK
 * itself (self-issued identity certificate) or the current epoch key EK in the TEE's secure
 * storage. A compromised app can thus use IK neither for arbitrary signatures nor to certify
 * a key it knows. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

#define PANICOR_TEE_PUB_LEN 65   /* 0x04 || X || Y */
#define PANICOR_TEE_SIG_LEN 64   /* r || s */
#define PANICOR_TEE_TBS_MAX 1024
#define PANICOR_TEE_EK_ID "panicor_ek" /* TEE secure storage id of the epoch key */

/* App side (REE), through esp_tee_service_call. */
/* Once, first thing at start-up: installs panicor's TEE brownout handler (XMC flash reset
 * before the reset; WORKAROUND, PLAN.md C46 step 2b). Idempotent. */
esp_err_t panicor_tee_init(void);
/* Self-test builds only: runs the TEE brownout handler (resets the chip). */
esp_err_t panicor_tee_bod_test(void);
esp_err_t panicor_tee_ik_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN]);
/* IK's signature over SHA-256(tbs); ESP_ERR_NOT_ALLOWED if the subject key is neither IK nor
 * the TEE's EK, ESP_ERR_INVALID_ARG if tbs is not a P-256 / ecdsa-with-SHA256 TBSCertificate. */
esp_err_t panicor_tee_ik_certify(const uint8_t *tbs, size_t len, uint8_t sig[PANICOR_TEE_SIG_LEN]);
