/* panicor's TEE services, machine mode (PLAN.md C46). Every pointer from the app is checked
 * to lie in app memory and its contents are copied into the TEE before use (the app could
 * change them meanwhile). */
#include <string.h>

#include "esp_crypto_periph_clk.h"
#include "esp_efuse_chip.h"
#include "esp_err.h"
#include "soc/efuse_reg.h"
#include "esp_tee_memory_utils.h"
#include "esp_tee_sec_storage.h"
#include "hal/ecdsa_hal.h"
#include "hal/ecdsa_ll.h"
#include "hal/ecdsa_types.h"
#include "mbedtls/platform_util.h"
#include "panicor_tee.h"
#include "pc_tbs.h"
#include "psa/crypto.h"

/* The ECDSA peripheral with the eFuse key (IK). On the C5 the Key Manager deploys the eFuse
 * key into the peripheral; ESP-TEE keeps the Key Manager for the TEE, which is why the app
 * cannot use the key at all (its driver retries forever). The sequence follows ESP-IDF's
 * PSA driver (psa_crypto_driver_esp_ecdsa.c); the hardware works little-endian. Services
 * run one at a time, and the app has no access to these peripherals: no locks. */
#define IK_TRIES 8

/* The eFuse block with purpose ECDSA_KEY_P256, read from the purpose registers directly:
 * ESP-IDF's eFuse API does not return inside the TEE (seen on the devkit, 2026-12-04). */
static int ik_block(void)
{
    uint32_t r1 = REG_READ(EFUSE_RD_REPEAT_DATA1_REG), r2 = REG_READ(EFUSE_RD_REPEAT_DATA2_REG);
    const uint32_t purpose[6] = {
        (r1 >> EFUSE_KEY_PURPOSE_0_S) & EFUSE_KEY_PURPOSE_0_V, (r1 >> EFUSE_KEY_PURPOSE_1_S) & EFUSE_KEY_PURPOSE_1_V,
        (r2 >> EFUSE_KEY_PURPOSE_2_S) & EFUSE_KEY_PURPOSE_2_V, (r2 >> EFUSE_KEY_PURPOSE_3_S) & EFUSE_KEY_PURPOSE_3_V,
        (r2 >> EFUSE_KEY_PURPOSE_4_S) & EFUSE_KEY_PURPOSE_4_V, (r2 >> EFUSE_KEY_PURPOSE_5_S) & EFUSE_KEY_PURPOSE_5_V,
    };
    for (int i = 0; i < 6; i++) {
        if (purpose[i] == ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY) {
            return EFUSE_BLK_KEY0 + i;
        }
    }
    return -1;
}

static void hw(bool on)
{
    esp_crypto_ecdsa_enable_periph_clk(on);
    esp_crypto_ecc_enable_periph_clk(on);
    esp_crypto_key_mgr_enable_periph_clk_no_reset(on);
    if (ecdsa_ll_is_mpi_required()) {
        esp_crypto_mpi_enable_periph_clk(on);
    }
}

static void reverse(const uint8_t *in, uint8_t *out, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        out[i] = in[n - 1 - i];
    }
}

static bool all_zero(const uint8_t *p, size_t n)
{
    uint8_t acc = 0;
    for (size_t i = 0; i < n; i++) {
        acc |= p[i];
    }
    return acc == 0;
}

static esp_err_t ik_pub(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    int blk = ik_block();
    if (blk < 0) {
        return ESP_ERR_NOT_FOUND;
    }
    ecdsa_hal_config_t conf = {.mode = ECDSA_MODE_EXPORT_PUBKEY, .curve = ECDSA_CURVE_SECP256R1, .efuse_key_blk = blk};
    uint8_t qx[32], qy[32];
    bool ok = false;
    hw(true);
    for (int i = 0; i < IK_TRIES && !ok; i++) {
        ecdsa_hal_export_pubkey(&conf, qx, qy, 32);
        ok = ecdsa_hal_get_operation_result() && !all_zero(qx, 32) && !all_zero(qy, 32);
    }
    hw(false);
    if (!ok) {
        return ESP_FAIL;
    }
    pub[0] = 0x04;
    reverse(qx, pub + 1, 32);
    reverse(qy, pub + 33, 32);
    return ESP_OK;
}

/* IK's signature (r || s, big-endian) over a SHA-256 hash, nonce from the TRNG. */
static esp_err_t ik_sign(const uint8_t hash[32], uint8_t sig[PANICOR_TEE_SIG_LEN])
{
    int blk = ik_block();
    if (blk < 0) {
        return ESP_ERR_NOT_FOUND;
    }
    ecdsa_hal_config_t conf = {.mode = ECDSA_MODE_SIGN_GEN,
                               .curve = ECDSA_CURVE_SECP256R1,
                               .sha_mode = ECDSA_Z_USER_PROVIDED,
                               .sign_type = ECDSA_K_TYPE_TRNG,
                               .efuse_key_blk = blk};
    uint8_t z[32], r[32], s[32];
    reverse(hash, z, 32);
    bool ok = false;
    hw(true);
    for (int i = 0; i < IK_TRIES && !ok; i++) {
        ecdsa_hal_gen_signature(&conf, z, r, s, 32);
        ok = ecdsa_hal_get_operation_result() && !all_zero(r, 32) && !all_zero(s, 32);
    }
    hw(false);
    if (ok) {
        reverse(r, sig, 32);
        reverse(s, sig + 32, 32);
    }
    mbedtls_platform_zeroize(r, sizeof(r));
    mbedtls_platform_zeroize(s, sizeof(s));
    return ok ? ESP_OK : ESP_FAIL;
}

static esp_err_t ek_pub(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    esp_tee_sec_storage_key_cfg_t cfg = {.id = PANICOR_TEE_EK_ID, .type = ESP_SEC_STG_KEY_ECDSA_SECP256R1};
    esp_tee_sec_storage_ecdsa_pubkey_t p;
    esp_err_t err = esp_tee_sec_storage_ecdsa_get_pubkey(&cfg, &p);
    if (err == ESP_OK) {
        pub[0] = 0x04;
        memcpy(pub + 1, p.pub_x, 32);
        memcpy(pub + 33, p.pub_y, 32);
    }
    return err;
}

esp_err_t _ss_panicor_tee_ik_pubkey(uint8_t *pub)
{
    if (!esp_tee_buf_in_ree(pub, PANICOR_TEE_PUB_LEN)) {
        return ESP_ERR_INVALID_ARG;
    }
    uint8_t local[PANICOR_TEE_PUB_LEN];
    esp_err_t err = ik_pub(local);
    if (err == ESP_OK) {
        memcpy(pub, local, sizeof(local));
    }
    return err;
}

esp_err_t _ss_panicor_tee_ik_certify(const uint8_t *tbs, size_t len, uint8_t *sig)
{
    static uint8_t buf[PANICOR_TEE_TBS_MAX];
    if (len == 0 || len > sizeof(buf) || !esp_tee_buf_in_ree(tbs, len) ||
        !esp_tee_buf_in_ree(sig, PANICOR_TEE_SIG_LEN)) {
        return ESP_ERR_INVALID_ARG;
    }
    memcpy(buf, tbs, len); /* checked and signed: the same bytes */

    uint8_t subject[PANICOR_TEE_PUB_LEN], key[PANICOR_TEE_PUB_LEN];
    if (!pc_tbs_subject_p256(buf, len, subject)) {
        return ESP_ERR_INVALID_ARG;
    }
    esp_err_t err = ik_pub(key);
    if (err != ESP_OK) {
        return err;
    }
    bool allowed = memcmp(subject, key, sizeof(key)) == 0;
    if (!allowed && ek_pub(key) == ESP_OK) {
        allowed = memcmp(subject, key, sizeof(key)) == 0;
    }
    if (!allowed) {
        return ESP_ERR_NOT_ALLOWED;
    }

    uint8_t hash[32], out[PANICOR_TEE_SIG_LEN];
    size_t n = 0;
    if (psa_hash_compute(PSA_ALG_SHA_256, buf, len, hash, sizeof(hash), &n) != PSA_SUCCESS || n != sizeof(hash)) {
        return ESP_FAIL;
    }
    if ((err = ik_sign(hash, out)) != ESP_OK) {
        return err;
    }
    memcpy(sig, out, sizeof(out));
    mbedtls_platform_zeroize(out, sizeof(out));
    return ESP_OK;
}

