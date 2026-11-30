/* keystore.h for the Linux build.
 *
 * Default: like keystore_sw.c (private scalar in NVS, software backend).
 * PANICOR_SIM_EFUSE_KEY (a file path): eFuse ECDSA semantics. The key lives in that file
 * (standing in for the read-protected eFuse block), so it survives an NVS erase; INFO
 * reports the eFuse backend, GENKEY needs the burn confirmation and never replaces an
 * existing key, and - like the ESP32-H2 - the public key is known only from NVS: after an NVS
 * erase GENKEY reports "public key unknown" until the host hands it back (SET_PUBKEY, checked
 * with a signature). The ECDSA peripheral itself is not emulated: signing is done in software
 * with PSA. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "keystore.h"
#include "mbedtls/platform_util.h"
#include "rng.h"
#include "store.h"

static const char *TAG = "ks-sim";

static const char *efuse_file(void)
{
    return getenv("PANICOR_SIM_EFUSE_KEY");
}

static esp_err_t load_d(uint8_t d[32])
{
    const char *p = efuse_file();
    if (!p) {
        return store_get_sw_key(d);
    }
    FILE *f = fopen(p, "rb");
    if (!f) {
        return ESP_ERR_NOT_FOUND;
    }
    size_t n = fread(d, 1, 32, f);
    fclose(f);
    return n == 32 ? ESP_OK : ESP_ERR_INVALID_SIZE;
}

static esp_err_t save_d(const uint8_t d[32])
{
    const char *p = efuse_file();
    if (!p) {
        return store_set_sw_key(d);
    }
    FILE *f = fopen(p, "wb");
    if (!f) {
        return ESP_FAIL;
    }
    size_t n = fwrite(d, 1, 32, f);
    return (fclose(f) == 0 && n == 32) ? ESP_OK : ESP_FAIL;
}

esp_err_t ks_init(void)
{
    ESP_LOGW(TAG, "simulated keystore (%s)", efuse_file() ? "eFuse semantics, key in a file" : "software, key in NVS");
    return ESP_OK;
}

uint8_t ks_backend(void)
{
    return efuse_file() ? KS_BACKEND_EFUSE_ECDSA : KS_BACKEND_SOFTWARE;
}

bool ks_generate_irreversible(void)
{
    return efuse_file() != NULL;
}

bool ks_has_key(void)
{
    uint8_t d[32];
    bool ok = load_d(d) == ESP_OK;
    mbedtls_platform_zeroize(d, sizeof(d));
    return ok;
}

void ks_serial(uint8_t out[KS_SERIAL_LEN])
{
    if (esp_read_mac(out, ESP_MAC_BASE) != ESP_OK) {
        memset(out, 0, KS_SERIAL_LEN);
    }
}

/* The private scalar as a volatile PSA key; destroy after use. */
static esp_err_t load(mbedtls_svc_key_id_t *id)
{
    uint8_t d[32];
    esp_err_t err = load_d(d);
    if (err == ESP_OK) {
        psa_key_attributes_t a;
        pc_p256_attributes(&a, false);
        err = psa_import_key(&a, d, sizeof(d), id) == PSA_SUCCESS ? ESP_OK : ESP_FAIL;
        psa_reset_key_attributes(&a);
    }
    mbedtls_platform_zeroize(d, sizeof(d));
    return err;
}

static esp_err_t derive_public(uint8_t pub[KS_PUBKEY_LEN])
{
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    ESP_RETURN_ON_ERROR(load(&id), TAG, "no key");
    size_t n = 0;
    psa_status_t st = psa_export_public_key(id, pub, KS_PUBKEY_LEN, &n);
    psa_destroy_key(id);
    return st == PSA_SUCCESS && n == KS_PUBKEY_LEN ? ESP_OK : ESP_FAIL;
}

esp_err_t ks_sign_hash(const uint8_t hash[32], uint8_t sig[PC_P256_SIG_LEN])
{
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    ESP_RETURN_ON_ERROR(load(&id), TAG, "no key");
    size_t n = 0;
    psa_status_t st = psa_sign_hash(id, PSA_ALG_ECDSA(PSA_ALG_SHA_256), hash, 32, sig, PC_P256_SIG_LEN, &n);
    psa_destroy_key(id);
    return st == PSA_SUCCESS && n == PC_P256_SIG_LEN ? ESP_OK : ESP_FAIL;
}

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    if (!efuse_file()) {
        return derive_public(pub);
    }
    if (!ks_has_key()) {
        return ESP_ERR_INVALID_STATE;
    }
    return store_get_pubkey(pub) == ESP_OK ? ESP_OK : ESP_ERR_NOT_FOUND; /* as on the H2 */
}

esp_err_t ks_adopt_public_key(const uint8_t pub[KS_PUBKEY_LEN])
{
    if (!efuse_file() || !ks_has_key()) {
        return ESP_ERR_INVALID_STATE;
    }
    uint8_t c[32], hash[32], sig[PC_P256_SIG_LEN];
    if (rng_fill(c, sizeof(c)) != ESP_OK || pc_sha256(c, sizeof(c), hash) != ESP_OK || ks_sign_hash(hash, sig) != ESP_OK ||
        pc_p256_verify(pub, hash, sig) != ESP_OK) {
        ESP_LOGW(TAG, "offered public key does not belong to the key: refused");
        return ESP_ERR_INVALID_ARG;
    }
    ESP_LOGW(TAG, "public key adopted after a signature check");
    return store_set_pubkey(pub);
}

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
    if (efuse_file() && ks_has_key()) {
        return ks_public_key(pub); /* like a burnt eFuse key: never replaced */
    }
    psa_key_attributes_t a;
    pc_p256_attributes(&a, true);
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    uint8_t d[32];
    size_t n = 0;
    esp_err_t err = ESP_FAIL;
    if (psa_generate_key(&a, &id) == PSA_SUCCESS && psa_export_key(id, d, sizeof(d), &n) == PSA_SUCCESS &&
        n == sizeof(d)) {
        err = save_d(d);
    }
    psa_destroy_key(id);
    psa_reset_key_attributes(&a);
    mbedtls_platform_zeroize(d, sizeof(d));
    ESP_RETURN_ON_ERROR(err, TAG, "generate/store key");
    ESP_RETURN_ON_ERROR(derive_public(pub), TAG, "public key");
    return efuse_file() ? store_set_pubkey(pub) : ESP_OK;
}
