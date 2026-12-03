/* Production backend (ESP32-H2, ESP32-C5): P-256 key in an eFuse key block, purpose ECDSA_KEY.
 *
 * - GENKEY on a device without such a block draws the key from PSA (TRNG), burns it
 *   (esp_efuse_write_key read-protects the block and write-protects its purpose), keeps
 *   only the public key, and destroys the private key. This is irreversible; provision.c
 *   only calls it after the host confirmed the burn (docs/protocol.md section 3).
 * - Signing runs in the ECDSA peripheral through ESP-IDF's PSA driver: the key is a PSA
 *   opaque key that only carries the block number (esp_ecdsa_opaque_key_t).
 * - Public key: the ESP32-C5 (SOC_ECDSA_SUPPORT_EXPORT_PUBKEY) exports it from the eFuse key
 *   (psa_export_public_key), nothing is kept in NVS. The H2 cannot: it is kept in NVS, and
 *   after an NVS erase the host hands it back; it is adopted only if a fresh signature
 *   verifies (ks_adopt_public_key, PLAN.md C32 option B).
 * - An existing key is never replaced. */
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
#include "soc/soc_caps.h"
#include "store.h"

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

esp_err_t ks_sign_hash(const uint8_t hash[32], uint8_t sig[PC_P256_SIG_LEN])
{
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    ESP_RETURN_ON_ERROR(open_key(&id), TAG, "key");
    size_t n = 0;
    psa_status_t st = psa_sign_hash(id, PSA_ALG_ECDSA(PSA_ALG_SHA_256), hash, 32, sig, PC_P256_SIG_LEN, &n);
    psa_destroy_key(id);
    ESP_RETURN_ON_FALSE(st == PSA_SUCCESS && n == PC_P256_SIG_LEN, ESP_FAIL, TAG, "sign: %d", (int)st);
    return ESP_OK;
}

/* A fresh signature by the eFuse key verifies with `pub`. */
static esp_err_t signs_for(const uint8_t pub[KS_PUBKEY_LEN])
{
    uint8_t challenge[32], hash[32], sig[PC_P256_SIG_LEN];
    ESP_RETURN_ON_ERROR(rng_fill(challenge, sizeof(challenge)), TAG, "random");
    ESP_RETURN_ON_ERROR(pc_sha256(challenge, sizeof(challenge), hash), TAG, "hash");
    ESP_RETURN_ON_ERROR(ks_sign_hash(hash, sig), TAG, "sign");
    return pc_p256_verify(pub, hash, sig);
}

#if SOC_ECDSA_SUPPORT_EXPORT_PUBKEY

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

/* The hardware gives the public key: nothing to adopt from the host. */
esp_err_t ks_adopt_public_key(const uint8_t pub[KS_PUBKEY_LEN])
{
    (void)pub;
    return ESP_ERR_INVALID_STATE;
}

#else

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    ESP_RETURN_ON_FALSE(s_have_block, ESP_ERR_INVALID_STATE, TAG, "no key");
    return store_get_pubkey(pub) == ESP_OK ? ESP_OK : ESP_ERR_NOT_FOUND;
}

esp_err_t ks_adopt_public_key(const uint8_t pub[KS_PUBKEY_LEN])
{
    ESP_RETURN_ON_FALSE(s_have_block, ESP_ERR_INVALID_STATE, TAG, "no key");
    if (signs_for(pub) != ESP_OK) {
        ESP_LOGW(TAG, "offered public key does not belong to the eFuse key: refused");
        return ESP_ERR_INVALID_ARG;
    }
    ESP_LOGW(TAG, "public key adopted after a signature check");
    return store_set_pubkey(pub);
}

#endif /* SOC_ECDSA_SUPPORT_EXPORT_PUBKEY */

static esp_efuse_block_t free_block(void)
{
#if SOC_EFUSE_BLOCK9_KEY_PURPOSE_QUIRK
    /* KEY5 (BLOCK9) cannot hold an ECDSA key on the H2. */
    const esp_efuse_block_t end = EFUSE_BLK_KEY5;
#else
    const esp_efuse_block_t end = EFUSE_BLK_KEY_MAX;
#endif
    for (esp_efuse_block_t b = EFUSE_BLK_KEY0; b < end; b++) {
        if (esp_efuse_key_block_unused(b)) {
            return b;
        }
    }
    return EFUSE_BLK_KEY_MAX;
}

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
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
#if SOC_ECDSA_SUPPORT_EXPORT_PUBKEY
        err = ESP_OK; /* the hardware exports the public key: no NVS copy */
#else
        /* Public key first: if the burn succeeds and the device then loses power, the key is
         * still usable. */
        err = store_set_pubkey(pub);
#endif
        if (err == ESP_OK) {
            ESP_LOGW(TAG, "burning the device key into eFuse block %d (irreversible)", (int)blk);
            err = esp_efuse_write_key(blk, ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY, le, sizeof(le));
        }
    }
    psa_destroy_key(id);
    psa_reset_key_attributes(&a);
    mbedtls_platform_zeroize(be, sizeof(be));
    mbedtls_platform_zeroize(le, sizeof(le));
    ESP_RETURN_ON_ERROR(err, TAG, "generate/burn key");

    s_have_block = true;
    s_block = blk;
#if SOC_ECDSA_SUPPORT_EXPORT_PUBKEY
    uint8_t hw[KS_PUBKEY_LEN];
    bool same = ks_public_key(hw) == ESP_OK && memcmp(hw, pub, KS_PUBKEY_LEN) == 0;
    if (!same || signs_for(pub) != ESP_OK) {
        ESP_LOGE(TAG, "burnt key does not match the generated public key");
        return ESP_FAIL;
    }
#else
    if (signs_for(pub) != ESP_OK) {
        /* The block is used up and what it holds is unknown: never report a wrong key. */
        store_erase_pubkey();
        ESP_LOGE(TAG, "burnt key does not match the generated public key");
        return ESP_FAIL;
    }
#endif
    return ESP_OK;
}

#endif
