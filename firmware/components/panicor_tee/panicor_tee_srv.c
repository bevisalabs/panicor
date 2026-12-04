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
#include "bootloader_flash.h"
#include "esp32c5/rom/rtc.h"
#include "esp_app_desc.h"
#include "esp_attr.h"
#include "esp_rom_sys.h"
#include "esp_system.h"
#include "esp_tee_intr.h"
#include "hal/brownout_ll.h"
#include "sdkconfig.h"
#include "soc/interrupts.h"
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

/* ESP-TEE's attestation key (TEE-only, the key the attestation token is signed with).
 * Created like ESP-TEE's attestation code does when it does not exist yet. */
static esp_err_t att_pub(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    esp_tee_sec_storage_key_cfg_t cfg = {.id = CONFIG_SECURE_TEE_ATT_KEY_STR_ID,
                                         .type = ESP_SEC_STG_KEY_ECDSA_SECP256R1,
                                         .flags = SEC_STORAGE_FLAG_TEE_ONLY};
    esp_err_t err = esp_tee_sec_storage_gen_key(&cfg);
    if (err != ESP_OK && err != ESP_ERR_INVALID_STATE) { /* INVALID_STATE: exists */
        return err;
    }
    esp_tee_sec_storage_ecdsa_pubkey_t p;
    if ((err = esp_tee_sec_storage_ecdsa_get_pubkey(&cfg, &p)) != ESP_OK) {
        return err;
    }
    pub[0] = 0x04;
    memcpy(pub + 1, p.pub_x, 32);
    memcpy(pub + 33, p.pub_y, 32);
    return ESP_OK;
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
    const uint8_t *name;
    size_t name_len;
    if (!pc_tbs_subject_p256_name(buf, len, subject, &name, &name_len)) {
        return ESP_ERR_INVALID_ARG;
    }
    /* The subject key must be one of the TEE's keys, under that key's own name. */
    esp_err_t err = ik_pub(key);
    if (err != ESP_OK) {
        return err;
    }
    bool allowed = memcmp(subject, key, sizeof(key)) == 0 && pc_tbs_name_cn_starts(name, name_len, PANICOR_TEE_CN_DEVICE);
    if (!allowed && ek_pub(key) == ESP_OK) {
        allowed = memcmp(subject, key, sizeof(key)) == 0 && pc_tbs_name_cn_starts(name, name_len, PANICOR_TEE_CN_EPOCH);
    }
#if CONFIG_SECURE_TEE_ATTESTATION
    if (!allowed && att_pub(key) == ESP_OK) {
        allowed = memcmp(subject, key, sizeof(key)) == 0 && pc_tbs_name_cn_starts(name, name_len, PANICOR_TEE_CN_ATTEST);
    }
#endif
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


/* ---- Brownout (PLAN.md C46 step 2b) ---------------------------------------------------
 * WORKAROUND — replace when ESP-TEE's own brownout handler (esp_tee/.../common/brownout.c)
 * implements its "TODO: resetting the flash during brownout". ESP-IDF's app-side handler
 * sends the XMC flash a reset when the supply drops, so a running erase/program stops
 * instead of continuing at low voltage; the TEE owns the brownout interrupt and skips that.
 * Everything here runs from TEE IRAM (the flash is being reset). */
static void IRAM_ATTR brownout_isr(void *arg)
{
    (void)arg;
    brownout_ll_intr_clear();
    bootloader_flash_reset_chip(); /* stops a running erase/program; harmless when idle */
    /* Reset-reason hint for the app (layout of esp_system's reset_reason.c: value in both
     * half-words, MSB set), so the host log shows the brownout. */
    uint32_t hint = (uint32_t)ESP_RST_BROWNOUT;
    REG_WRITE(RTC_RESET_CAUSE_REG, hint | (hint << 16) | 0x80000000u);
    esp_rom_software_reset_system();
    for (;;) {
    }
}

esp_err_t _ss_panicor_tee_init(void)
{
    static bool done;
    if (!done) {
        /* replaces the TEE's handler for the same source (one handler per source) */
        vector_desc_t vd = {.source = ETS_LP_RTC_TIMER_INTR_SOURCE, .isr = brownout_isr, .arg = NULL, .next = NULL};
        esp_tee_intr_register(&vd);
        done = true;
    }
    return ESP_OK;
}

/* Self-test only (CONFIG_PANICOR_TEE_SELFTEST): runs the brownout handler as if the detector
 * had fired (flash reset, reason hint, reset). Elsewhere refused. */
esp_err_t _ss_panicor_tee_bod_test(void)
{
#if CONFIG_PANICOR_TEE_SELFTEST
    brownout_isr(NULL);
#endif
    return ESP_ERR_NOT_SUPPORTED;
}

/* The attestation public key (created if missing), for the app to request its certificate. */
esp_err_t _ss_panicor_tee_att_pubkey(uint8_t *pub)
{
#if CONFIG_SECURE_TEE_ATTESTATION
    if (!esp_tee_buf_in_ree(pub, PANICOR_TEE_PUB_LEN)) {
        return ESP_ERR_INVALID_ARG;
    }
    uint8_t local[PANICOR_TEE_PUB_LEN];
    esp_err_t err = att_pub(local);
    if (err == ESP_OK) {
        memcpy(pub, local, sizeof(local));
    }
    return err;
#else
    (void)pub;
    return ESP_ERR_NOT_SUPPORTED;
#endif
}

/* The running TEE's secure version (its app descriptor), for the app's TEE update check:
 * a TEE image with a lower one is refused (ESP-TEE has no TEE anti-rollback in this ESP-IDF). */
extern const esp_app_desc_t esp_app_desc;

esp_err_t _ss_panicor_tee_secure_version(uint32_t *out)
{
    if (!esp_tee_buf_in_ree(out, sizeof(*out))) {
        return ESP_ERR_INVALID_ARG;
    }
    *out = esp_app_desc.secure_version;
    return ESP_OK;
}
