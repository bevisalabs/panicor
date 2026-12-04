#include "panicor_tee.h"

#include "sdkconfig.h"

#if CONFIG_SECURE_ENABLE_TEE

#include "esp_tee.h"
#include "secure_service_num.h"

esp_err_t panicor_tee_ik_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    /* Like ESP-IDF's own secure storage calls: scheduler and non-IRAM interrupts off, so no
     * other TEE call can start while this one runs (TEE calls are serialised; seen as a hang
     * from the link task otherwise). */
    return (esp_err_t)esp_tee_service_call(2, SS_PANICOR_TEE_IK_PUBKEY, pub);
}

esp_err_t panicor_tee_ik_certify(const uint8_t *tbs, size_t len, uint8_t sig[PANICOR_TEE_SIG_LEN])
{
    return (esp_err_t)esp_tee_service_call(4, SS_PANICOR_TEE_IK_CERTIFY, tbs, len, sig);
}

#else

esp_err_t panicor_tee_ik_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    (void)pub;
    return ESP_ERR_NOT_SUPPORTED;
}

esp_err_t panicor_tee_ik_certify(const uint8_t *tbs, size_t len, uint8_t sig[PANICOR_TEE_SIG_LEN])
{
    (void)tbs;
    (void)len;
    (void)sig;
    return ESP_ERR_NOT_SUPPORTED;
}
#endif
