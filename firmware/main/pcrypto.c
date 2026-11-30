#include "pcrypto.h"

#include "mbedtls/psa_util.h"

esp_err_t pc_sha256(const void *data, size_t len, uint8_t out[32])
{
    size_t n = 0;
    psa_status_t st = psa_hash_compute(PSA_ALG_SHA_256, data, len, out, 32, &n);
    return st == PSA_SUCCESS && n == 32 ? ESP_OK : ESP_FAIL;
}

esp_err_t pc_p256_verify(const uint8_t pub[PC_P256_PUB_LEN], const uint8_t hash[32], const uint8_t sig[PC_P256_SIG_LEN])
{
    psa_key_attributes_t a = PSA_KEY_ATTRIBUTES_INIT;
    psa_set_key_type(&a, PSA_KEY_TYPE_ECC_PUBLIC_KEY(PSA_ECC_FAMILY_SECP_R1));
    psa_set_key_bits(&a, 256);
    psa_set_key_usage_flags(&a, PSA_KEY_USAGE_VERIFY_HASH);
    psa_set_key_algorithm(&a, PSA_ALG_ECDSA(PSA_ALG_SHA_256));
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    psa_status_t st = psa_import_key(&a, pub, PC_P256_PUB_LEN, &id);
    if (st == PSA_SUCCESS) {
        st = psa_verify_hash(id, PSA_ALG_ECDSA(PSA_ALG_SHA_256), hash, 32, sig, PC_P256_SIG_LEN);
        psa_destroy_key(id);
    }
    psa_reset_key_attributes(&a);
    return st == PSA_SUCCESS ? ESP_OK : ESP_FAIL;
}

size_t pc_p256_sig_to_der(const uint8_t raw[PC_P256_SIG_LEN], uint8_t *der, size_t cap)
{
    size_t n = 0;
    return mbedtls_ecdsa_raw_to_der(256, raw, PC_P256_SIG_LEN, der, cap, &n) == 0 ? n : 0;
}

void pc_p256_attributes(psa_key_attributes_t *a, bool exportable)
{
    *a = psa_key_attributes_init();
    psa_set_key_type(a, PSA_KEY_TYPE_ECC_KEY_PAIR(PSA_ECC_FAMILY_SECP_R1));
    psa_set_key_bits(a, 256);
    psa_set_key_usage_flags(a, PSA_KEY_USAGE_SIGN_HASH | PSA_KEY_USAGE_VERIFY_HASH |
                                   (exportable ? PSA_KEY_USAGE_EXPORT : 0));
    psa_set_key_algorithm(a, PSA_ALG_ECDSA(PSA_ALG_SHA_256));
}
