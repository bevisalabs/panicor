/* Attestation bundle for the host (PLAN.md C46, docs/protocol.md "Attestation"):
 * `u16 cert_len ‖ attestation certificate (DER, issued by IK) ‖ ESP-TEE token (JSON)`,
 * built once per nonce and served in chunks. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "pc_app.h"

/* The chunk at `offset` for `nonce` (a new nonce builds a new bundle). Returns a
 * PC_ATTEST_* status; on PC_ATTEST_OK *len (0..PC_ATTEST_CHUNK) bytes are in `data` and
 * *total is the bundle size. */
uint8_t attest_chunk(const uint8_t nonce[PC_ATTEST_NONCE_LEN], uint16_t offset, uint8_t data[PC_ATTEST_CHUNK],
                     size_t *len, uint16_t *total);
