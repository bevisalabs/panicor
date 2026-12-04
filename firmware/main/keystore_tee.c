/* Device identity key IK under ESP-TEE (PLAN.md C46): the key stays in its eFuse key block
 * (purpose ECDSA_KEY_P256, burnt in the key stage before the first secure boot), but only the
 * TEE drives the ECDSA peripheral with it (components/panicor_tee): it exports the public key
 * and signs certificates for IK itself or the TEE-held epoch key, nothing else. GENKEY cannot
 * burn a key here (no eFuse writes from the app next to the TEE; RD_DIS is locked anyway). */
#include "sdkconfig.h"

#if CONFIG_SECURE_ENABLE_TEE

#include <string.h>

#include "esp_check.h"
#include "esp_efuse.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "keystore.h"
#include "panicor_tee.h"

static const char *TAG = "ks-tee";

_Static_assert(KS_PUBKEY_LEN == PANICOR_TEE_PUB_LEN, "public key length");
_Static_assert(PC_P256_SIG_LEN == PANICOR_TEE_SIG_LEN, "signature length");

static bool s_have_key;

esp_err_t ks_init(void)
{
    s_have_key = esp_efuse_find_purpose(ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY, NULL);
    if (s_have_key) {
        ESP_LOGI(TAG, "device key in eFuse, used through the TEE");
    } else {
        ESP_LOGW(TAG, "no device key burnt (the key stage burns it before the first secure boot)");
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
    return s_have_key;
}

void ks_serial(uint8_t out[KS_SERIAL_LEN])
{
    if (esp_read_mac(out, ESP_MAC_BASE) != ESP_OK) {
        memset(out, 0, KS_SERIAL_LEN);
    }
}

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    ESP_RETURN_ON_FALSE(s_have_key, ESP_ERR_INVALID_STATE, TAG, "no key");
    return panicor_tee_ik_pubkey(pub);
}

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
    if (!s_have_key) {
        ESP_LOGE(TAG, "GENKEY: no device key, and none can be burnt next to the TEE");
        return ESP_ERR_NOT_SUPPORTED;
    }
    return ks_public_key(pub); /* never replace a burnt key */
}

esp_err_t ks_certify(const uint8_t *tbs, size_t len, uint8_t sig[PC_P256_SIG_LEN])
{
    ESP_RETURN_ON_FALSE(s_have_key, ESP_ERR_INVALID_STATE, TAG, "no key");
    esp_err_t err = panicor_tee_ik_certify(tbs, len, sig);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "the TEE refused or failed to certify: %s", esp_err_to_name(err));
    }
    return err;
}

#endif
