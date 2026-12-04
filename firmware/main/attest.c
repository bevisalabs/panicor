#include "attest.h"

#include <string.h>

#include "epoch.h"
#include "esp_log.h"
#include "sdkconfig.h"
#if CONFIG_SECURE_ENABLE_TEE
#include "panicor_tee.h"
#endif

static const char *TAG = "attest";

#if CONFIG_SECURE_ENABLE_TEE && CONFIG_SECURE_TEE_ATTESTATION

static uint8_t s_bundle[PC_ATTEST_MAX];
static size_t s_len;
static uint8_t s_nonce[PC_ATTEST_NONCE_LEN];
static bool s_valid;

static bool build(const uint8_t nonce[PC_ATTEST_NONCE_LEN])
{
    s_valid = false;
    size_t cert_len = 0, token_len = 0;
    if (epoch_attest_cert(s_bundle + 2, sizeof(s_bundle) - 2, &cert_len) != ESP_OK || cert_len > 0xFFFF) {
        ESP_LOGE(TAG, "no attestation certificate");
        return false;
    }
    s_bundle[0] = (uint8_t)cert_len;
    s_bundle[1] = (uint8_t)(cert_len >> 8);
    uint8_t *token = s_bundle + 2 + cert_len;
    esp_err_t err = panicor_tee_att_token(nonce, token, sizeof(s_bundle) - 2 - cert_len, &token_len);
    if (err != ESP_OK || token_len == 0) {
        ESP_LOGE(TAG, "attestation token: %d", (int)err);
        return false;
    }
    /* the token is a NUL-terminated JSON string; the NUL is not sent */
    while (token_len > 0 && token[token_len - 1] == 0) {
        token_len--;
    }
    s_len = 2 + cert_len + token_len;
    memcpy(s_nonce, nonce, sizeof(s_nonce));
    s_valid = true;
    return true;
}

uint8_t attest_chunk(const uint8_t nonce[PC_ATTEST_NONCE_LEN], uint16_t offset, uint8_t data[PC_ATTEST_CHUNK],
                     size_t *len, uint16_t *total)
{
    *len = 0;
    *total = 0;
    if ((!s_valid || memcmp(nonce, s_nonce, sizeof(s_nonce)) != 0) && !build(nonce)) {
        return PC_ATTEST_FAILED;
    }
    if (offset > s_len) {
        return PC_ATTEST_BAD_OFFSET;
    }
    size_t n = s_len - offset < PC_ATTEST_CHUNK ? s_len - offset : PC_ATTEST_CHUNK;
    memcpy(data, s_bundle + offset, n);
    *len = n;
    *total = (uint16_t)s_len;
    return PC_ATTEST_OK;
}

#else

uint8_t attest_chunk(const uint8_t nonce[PC_ATTEST_NONCE_LEN], uint16_t offset, uint8_t data[PC_ATTEST_CHUNK],
                     size_t *len, uint16_t *total)
{
    (void)nonce;
    (void)offset;
    (void)data;
    (void)TAG;
    *len = 0;
    *total = 0;
    return PC_ATTEST_UNSUPPORTED;
}

#endif
