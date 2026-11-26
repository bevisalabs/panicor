/* keystore.h for the Linux build.
 *
 * Default: like keystore_sw.c (private scalar in NVS, software backend).
 * PANICOR_SIM_EFUSE_KEY (a file path): eFuse ECDSA semantics. The key lives in that file
 * (standing in for the read-protected eFuse block), so it survives an NVS erase; INFO
 * reports the eFuse backend, GENKEY needs the burn confirmation and never replaces an
 * existing key. The ECDSA peripheral itself is not emulated: signing is done in software. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "keystore.h"
#include "mbedtls/ecp.h"
#include "mbedtls/platform_util.h"
#include "rng.h"
#include "store.h"

static const char *TAG = "ks-sim";

/* SEC1 ECPrivateKey for prime256v1 without the optional public key; mbedTLS derives it. */
static const uint8_t SEC1_HEAD[] = {0x30, 0x31, 0x02, 0x01, 0x01, 0x04, 0x20};
static const uint8_t SEC1_TAIL[] = {0xa0, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07};
#define SEC1_LEN (sizeof(SEC1_HEAD) + 32 + sizeof(SEC1_TAIL))

static const uint8_t SPKI_P256_PREFIX[] = {0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48,
                                           0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48,
                                           0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00};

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

static esp_err_t load_pk(mbedtls_pk_context *pk)
{
    uint8_t der[SEC1_LEN];
    memcpy(der, SEC1_HEAD, sizeof(SEC1_HEAD));
    esp_err_t err = load_d(der + sizeof(SEC1_HEAD));
    if (err == ESP_OK) {
        memcpy(der + sizeof(SEC1_HEAD) + 32, SEC1_TAIL, sizeof(SEC1_TAIL));
        int r = mbedtls_pk_parse_key(pk, der, sizeof(der), NULL, 0, rng_mbedtls, NULL);
        err = r == 0 ? ESP_OK : ESP_FAIL;
    }
    mbedtls_platform_zeroize(der, sizeof(der));
    return err;
}

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    esp_err_t err = load_pk(&pk);
    if (err == ESP_OK) {
        uint8_t buf[sizeof(SPKI_P256_PREFIX) + KS_PUBKEY_LEN];
        int n = mbedtls_pk_write_pubkey_der(&pk, buf, sizeof(buf));
        if (n == (int)sizeof(buf) && memcmp(buf, SPKI_P256_PREFIX, sizeof(SPKI_P256_PREFIX)) == 0) {
            memcpy(pub, buf + sizeof(SPKI_P256_PREFIX), KS_PUBKEY_LEN);
        } else {
            err = ESP_FAIL;
        }
    }
    mbedtls_pk_free(&pk);
    return err;
}

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
    if (efuse_file() && ks_has_key()) {
        return ks_public_key(pub); /* like a burnt eFuse key: never replaced */
    }
    mbedtls_ecp_keypair kp;
    mbedtls_ecp_keypair_init(&kp);
    uint8_t d[32];
    size_t dlen = 0;
    int r = mbedtls_ecp_gen_key(MBEDTLS_ECP_DP_SECP256R1, &kp, rng_mbedtls, NULL);
    if (r == 0) {
        r = mbedtls_ecp_write_key_ext(&kp, &dlen, d, sizeof(d));
    }
    mbedtls_ecp_keypair_free(&kp);
    esp_err_t err = (r == 0 && dlen == sizeof(d)) ? save_d(d) : ESP_FAIL;
    mbedtls_platform_zeroize(d, sizeof(d));
    ESP_RETURN_ON_ERROR(err, TAG, "generate/store key (%d)", r);
    return ks_public_key(pub);
}

esp_err_t ks_tls_key(mbedtls_pk_context *pk)
{
    return load_pk(pk);
}
