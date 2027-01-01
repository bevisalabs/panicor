/* Production backend (ESP32-C5): P-256 key in an eFuse key block, purpose ECDSA_KEY (P-256).
 *
 * - GENKEY on a device without such a block draws the key from PSA (TRNG), burns it
 *   (esp_efuse_write_key read-protects the block and write-protects its purpose), keeps
 *   only the public key, and destroys the private key. This is irreversible; provision.c
 *   only calls it after the host confirmed the burn (docs/protocol.md section 3).
 * - Signing runs in the ECDSA peripheral through ESP-IDF's PSA driver: the key is a PSA
 *   opaque key that only carries the block number (esp_ecdsa_opaque_key_t).
 * - Public key: exported from the eFuse key by the ECDSA peripheral (psa_export_public_key);
 *   nothing is kept in NVS, so an NVS erase loses nothing.
 * - An existing key is never replaced.
 * - Key stage (PANICOR_KEYSTAGE_TEE_KEY_BLOCK >= 0): GENKEY first burns the TEE storage key
 *   (HMAC_UP, hardware RNG) into that block, then the device key (PLAN.md C46 step 5). */
#include "sdkconfig.h"

#if CONFIG_PANICOR_KEYSTORE_EFUSE_ECDSA

#include <string.h>

#include "esp_check.h"
#include "esp_efuse.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "keystore.h"
#include "mbedtls/platform_util.h"
#include "psa_crypto_driver_esp_ecdsa.h"
#include "rng.h"

static const char *TAG = "ks-ecdsa";

static bool s_have_block;
static esp_efuse_block_t s_block;

esp_err_t ks_init(void)
{
    s_have_block = esp_efuse_find_purpose(ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY, &s_block);
    if (s_have_block) {
        ESP_LOGI(TAG, "device key in eFuse block %d", (int)s_block);
    } else {
        ESP_LOGW(TAG, "no device key burnt yet");
    }
    return ESP_OK;
}

uint8_t ks_backend(void)
{
    return KS_BACKEND_EFUSE_ECDSA;
}

bool ks_generate_irreversible(void)
{
    return true;
}

bool ks_has_key(void)
{
    return s_have_block;
}

void ks_serial(uint8_t out[KS_SERIAL_LEN])
{
    if (esp_read_mac(out, ESP_MAC_BASE) != ESP_OK) {
        memset(out, 0, KS_SERIAL_LEN);
    }
}

/* The eFuse key as a volatile PSA opaque key (only its block number); destroy after use. */
static esp_err_t open_key(mbedtls_svc_key_id_t *id)
{
    ESP_RETURN_ON_FALSE(s_have_block, ESP_ERR_INVALID_STATE, TAG, "no key");
    esp_ecdsa_opaque_key_t key = {.curve = ESP_ECDSA_CURVE_SECP256R1, .efuse_block = (uint8_t)s_block};
    psa_key_attributes_t a = PSA_KEY_ATTRIBUTES_INIT;
    psa_set_key_type(&a, PSA_KEY_TYPE_ECC_KEY_PAIR(PSA_ECC_FAMILY_SECP_R1));
    psa_set_key_bits(&a, 256);
    psa_set_key_usage_flags(&a, PSA_KEY_USAGE_SIGN_HASH);
    psa_set_key_algorithm(&a, PSA_ALG_ECDSA(PSA_ALG_SHA_256));
    psa_set_key_lifetime(&a, PSA_KEY_LIFETIME_ESP_ECDSA_VOLATILE);
    psa_status_t st = psa_import_key(&a, (const uint8_t *)&key, sizeof(key), id);
    psa_reset_key_attributes(&a);
    ESP_RETURN_ON_FALSE(st == PSA_SUCCESS, ESP_FAIL, TAG, "opaque key: %d", (int)st);
    return ESP_OK;
}

static esp_err_t sign_hash(const uint8_t hash[32], uint8_t sig[PC_P256_SIG_LEN])
{
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    ESP_RETURN_ON_ERROR(open_key(&id), TAG, "key");
    size_t n = 0;
    psa_status_t st = psa_sign_hash(id, PSA_ALG_ECDSA(PSA_ALG_SHA_256), hash, 32, sig, PC_P256_SIG_LEN, &n);
    psa_destroy_key(id);
    ESP_RETURN_ON_FALSE(st == PSA_SUCCESS && n == PC_P256_SIG_LEN, ESP_FAIL, TAG, "sign: %d", (int)st);
    return ESP_OK;
}

esp_err_t ks_certify(const uint8_t *tbs, size_t len, uint8_t sig[PC_P256_SIG_LEN])
{
    uint8_t hash[32];
    ESP_RETURN_ON_ERROR(pc_sha256(tbs, len, hash), TAG, "hash");
    return sign_hash(hash, sig);
}

/* A fresh signature by the eFuse key verifies with `pub`. */
static esp_err_t signs_for(const uint8_t pub[KS_PUBKEY_LEN])
{
    uint8_t challenge[32], hash[32], sig[PC_P256_SIG_LEN];
    ESP_RETURN_ON_ERROR(rng_fill(challenge, sizeof(challenge)), TAG, "random");
    ESP_RETURN_ON_ERROR(pc_sha256(challenge, sizeof(challenge), hash), TAG, "hash");
    ESP_RETURN_ON_ERROR(sign_hash(hash, sig), TAG, "sign");
    return pc_p256_verify(pub, hash, sig);
}

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    ESP_RETURN_ON_ERROR(open_key(&id), TAG, "key");
    size_t n = 0;
    psa_status_t st = psa_export_public_key(id, pub, KS_PUBKEY_LEN, &n);
    psa_destroy_key(id);
    ESP_RETURN_ON_FALSE(st == PSA_SUCCESS && n == KS_PUBKEY_LEN, ESP_FAIL, TAG, "export public key: %d", (int)st);
    return ESP_OK;
}


static esp_efuse_block_t free_block(void)
{
    for (esp_efuse_block_t b = EFUSE_BLK_KEY0; b < EFUSE_BLK_KEY_MAX; b++) {
        if (esp_efuse_key_block_unused(b)) {
            return b;
        }
    }
    return EFUSE_BLK_KEY_MAX;
}

#if CONFIG_PANICOR_KEYSTAGE_TEE_KEY_BLOCK >= 0
/* The TEE storage key: kept when already there, refused when the block holds something else. */
static esp_err_t tee_storage_key(void)
{
    const esp_efuse_block_t blk = (esp_efuse_block_t)(EFUSE_BLK_KEY0 + CONFIG_PANICOR_KEYSTAGE_TEE_KEY_BLOCK);
    if (esp_efuse_get_key_purpose(blk) == ESP_EFUSE_KEY_PURPOSE_HMAC_UP) {
        return ESP_OK;
    }
    ESP_RETURN_ON_FALSE(esp_efuse_key_block_unused(blk), ESP_ERR_INVALID_STATE, TAG,
                        "eFuse block %d is used otherwise: no TEE storage key", (int)blk);
    uint8_t key[32];
    esp_err_t err = rng_fill(key, sizeof(key));
    if (err == ESP_OK) {
        ESP_LOGW(TAG, "burning the TEE storage key (HMAC_UP) into eFuse block %d (irreversible)", (int)blk);
        err = esp_efuse_write_key(blk, ESP_EFUSE_KEY_PURPOSE_HMAC_UP, key, sizeof(key));
    }
    mbedtls_platform_zeroize(key, sizeof(key));
    ESP_RETURN_ON_ERROR(err, TAG, "TEE storage key");
    ESP_RETURN_ON_FALSE(esp_efuse_get_key_purpose(blk) == ESP_EFUSE_KEY_PURPOSE_HMAC_UP && esp_efuse_get_key_dis_read(blk),
                        ESP_FAIL, TAG, "TEE storage key not read-protected with purpose HMAC_UP");
    return ESP_OK;
}
#endif

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
#if CONFIG_PANICOR_KEYSTAGE_TEE_KEY_BLOCK >= 0
    /* first: the device key takes the first free block afterwards (KEY0 on a blank chip) */
    ESP_RETURN_ON_ERROR(tee_storage_key(), TAG, "TEE storage key");
#endif
    if (s_have_block) {
        return ks_public_key(pub); /* never replace a burnt key */
    }
    esp_efuse_block_t blk = free_block();
    ESP_RETURN_ON_FALSE(blk != EFUSE_BLK_KEY_MAX, ESP_ERR_NOT_FOUND, TAG, "no free eFuse key block");

    psa_key_attributes_t a;
    pc_p256_attributes(&a, true);
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    uint8_t be[32], le[32];
    size_t dlen = 0, plen = 0;
    esp_err_t err = ESP_FAIL;
    if (psa_generate_key(&a, &id) == PSA_SUCCESS && psa_export_key(id, be, sizeof(be), &dlen) == PSA_SUCCESS &&
        dlen == sizeof(be) && psa_export_public_key(id, pub, KS_PUBKEY_LEN, &plen) == PSA_SUCCESS &&
        plen == KS_PUBKEY_LEN) {
        /* The ECDSA peripheral reads the key little-endian. */
        for (size_t i = 0; i < 32; i++) {
            le[i] = be[31 - i];
        }
        ESP_LOGW(TAG, "burning the device key into eFuse block %d (irreversible)", (int)blk);
        err = esp_efuse_write_key(blk, ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY, le, sizeof(le));
    }
    psa_destroy_key(id);
    psa_reset_key_attributes(&a);
    mbedtls_platform_zeroize(be, sizeof(be));
    mbedtls_platform_zeroize(le, sizeof(le));
    ESP_RETURN_ON_ERROR(err, TAG, "generate/burn key");

    s_have_block = true;
    s_block = blk;
    uint8_t hw[KS_PUBKEY_LEN];
    bool same = ks_public_key(hw) == ESP_OK && memcmp(hw, pub, KS_PUBKEY_LEN) == 0;
    if (!same || signs_for(pub) != ESP_OK) {
        /* the block is used up and what it holds is unknown: never report a wrong key */
        ESP_LOGE(TAG, "burnt key does not match the generated public key");
        return ESP_FAIL;
    }
    return ESP_OK;
}

#endif
