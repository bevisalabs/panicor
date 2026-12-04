/* Development backend: the private scalar lives in NVS. Extractable with physical access
 * unless flash + NVS encryption are on, and even then by anyone who can run code on the chip.
 * Do not use for a deployed device. PSA: the scalar is imported for each use. */
#include "sdkconfig.h"

#if CONFIG_PANICOR_KEYSTORE_SOFTWARE

#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "keystore.h"
#include "mbedtls/platform_util.h"
#include "store.h"

static const char *TAG = "ks-sw";

esp_err_t ks_init(void)
{
    ESP_LOGW(TAG, "software keystore: development only, the device key is extractable");
    return ESP_OK;
}

uint8_t ks_backend(void)
{
    return KS_BACKEND_SOFTWARE;
}

bool ks_generate_irreversible(void)
{
    return false;
}

bool ks_has_key(void)
{
    uint8_t d[32];
    bool ok = store_get_sw_key(d) == ESP_OK;
    mbedtls_platform_zeroize(d, sizeof(d));
    return ok;
}

void ks_serial(uint8_t out[KS_SERIAL_LEN])
{
    if (esp_read_mac(out, ESP_MAC_BASE) != ESP_OK) {
        memset(out, 0, KS_SERIAL_LEN);
    }
}

/* The stored scalar as a volatile PSA key; destroy after use. */
static esp_err_t load(mbedtls_svc_key_id_t *id)
{
    uint8_t d[32];
    esp_err_t err = store_get_sw_key(d);
    if (err == ESP_OK) {
        psa_key_attributes_t a;
        pc_p256_attributes(&a, false);
        err = psa_import_key(&a, d, sizeof(d), id) == PSA_SUCCESS ? ESP_OK : ESP_FAIL;
        psa_reset_key_attributes(&a);
    }
    mbedtls_platform_zeroize(d, sizeof(d));
    return err;
}

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    ESP_RETURN_ON_ERROR(load(&id), TAG, "no key");
    size_t n = 0;
    psa_status_t st = psa_export_public_key(id, pub, KS_PUBKEY_LEN, &n);
    psa_destroy_key(id);
    return st == PSA_SUCCESS && n == KS_PUBKEY_LEN ? ESP_OK : ESP_FAIL;
}

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
    psa_key_attributes_t a;
    pc_p256_attributes(&a, true);
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    uint8_t d[32];
    size_t n = 0;
    esp_err_t err = ESP_FAIL;
    if (psa_generate_key(&a, &id) == PSA_SUCCESS && psa_export_key(id, d, sizeof(d), &n) == PSA_SUCCESS &&
        n == sizeof(d)) {
        err = store_set_sw_key(d);
    }
    psa_destroy_key(id);
    psa_reset_key_attributes(&a);
    mbedtls_platform_zeroize(d, sizeof(d));
    ESP_RETURN_ON_ERROR(err, TAG, "generate/store key");
    return ks_public_key(pub);
}

static esp_err_t sign_hash(const uint8_t hash[32], uint8_t sig[PC_P256_SIG_LEN])
{
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    ESP_RETURN_ON_ERROR(load(&id), TAG, "no key");
    size_t n = 0;
    psa_status_t st = psa_sign_hash(id, PSA_ALG_ECDSA(PSA_ALG_SHA_256), hash, 32, sig, PC_P256_SIG_LEN, &n);
    psa_destroy_key(id);
    return st == PSA_SUCCESS && n == PC_P256_SIG_LEN ? ESP_OK : ESP_FAIL;
}

esp_err_t ks_certify(const uint8_t *tbs, size_t len, uint8_t sig[PC_P256_SIG_LEN])
{
    uint8_t hash[32];
    ESP_RETURN_ON_ERROR(pc_sha256(tbs, len, hash), TAG, "hash");
    return sign_hash(hash, sig);
}

#endif
