/* Epoch key challenge while armed (PLAN.md C17, docs/protocol.md): the host sends 32 random
 * bytes, the device answers with an ECDSA signature by the epoch key over
 * SHA-256(PC_CHALLENGE_DOMAIN || challenge). Signing runs in its own task below the session
 * priority, so telemetry keeps flowing while a signature is computed. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"
#include "mbedtls/pk.h"
#include "pc_app.h"

/* Once at start-up. */
esp_err_t challenge_init(void);

/* Per session: sign with `key` (the session's epoch key, unchanged until challenge_end). */
void challenge_begin(mbedtls_pk_context *key);
/* Queue a challenge; false if one is still being signed (the host sends one at a time). */
bool challenge_submit(const uint8_t c[PC_CHALLENGE_LEN]);
/* A finished signature, once per challenge: true and the DER signature, or false. Sets *failed
 * if signing failed. */
bool challenge_take(uint8_t sig[PC_SIG_MAX], size_t *len, bool *failed);
/* Wait for a signature in progress, then forget the key (before the key is freed). */
void challenge_end(void);
