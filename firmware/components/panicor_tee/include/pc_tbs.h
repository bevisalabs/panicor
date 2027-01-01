/* Minimal DER reading of an X.509 TBSCertificate for the TEE's certify policy (PLAN.md C46):
 * the subject public key, only if it is a P-256 key and the certificate is to be signed with
 * ecdsa-with-SHA256. Portable C without allocation, host-tested (panicor_core/test). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define PC_TBS_PUB_LEN 65 /* 0x04 || X || Y */

/* The whole buffer must be exactly one TBSCertificate SEQUENCE. */
bool pc_tbs_subject_p256(const uint8_t *tbs, size_t len, uint8_t pub[PC_TBS_PUB_LEN]);
/* As above, and the subject Name (DER, whole SEQUENCE) inside `tbs`. */
bool pc_tbs_subject_p256_name(const uint8_t *tbs, size_t len, uint8_t pub[PC_TBS_PUB_LEN], const uint8_t **name,
                              size_t *name_len);
/* The subject Name has at least one CommonName and every CommonName (UTF8String or
 * PrintableString) starts with `prefix` — the TEE binds each key to its certificate name
 * (PLAN.md C46); a second, different CN fails. */
bool pc_tbs_name_cn_starts(const uint8_t *name, size_t name_len, const char *prefix);
