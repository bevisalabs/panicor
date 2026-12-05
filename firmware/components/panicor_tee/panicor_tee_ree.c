#include "panicor_tee.h"

#include "sdkconfig.h"

#if CONFIG_SECURE_ENABLE_TEE

#include "esp_tee.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "secure_service_num.h"

/* Services that touch the TEE's flash (secure storage, image hashing) run with the scheduler
 * suspended and non-IRAM interrupts off, as ESP-IDF's own secure storage and attestation
 * wrappers do: while the TEE works on the flash the cache is off, and a task switched in
 * meanwhile would execute garbage from flash (seen: the sensor task, "Illegal instruction",
 * PLAN.md C46). That variant skips the app-side mutex; when another task's TEE call is still
 * in progress the TEE refuses the call (-1, re-entrancy check) instead of hanging: retried. */
#define TEE_BUSY ((uint32_t)-1)
#define TEE_RETRIES 20

#define FLASH_CALL(...)                                                                                     \
    do {                                                                                                    \
        uint32_t r_ = TEE_BUSY;                                                                             \
        for (int i_ = 0; i_ < TEE_RETRIES && r_ == TEE_BUSY; i_++) {                                        \
            r_ = esp_tee_service_call_with_noniram_intr_disabled(__VA_ARGS__);                              \
            if (r_ == TEE_BUSY) {                                                                           \
                vTaskDelay(1);                                                                              \
            }                                                                                               \
        }                                                                                                   \
        return (esp_err_t)r_;                                                                               \
    } while (0)

esp_err_t panicor_tee_init(void)
{
    return (esp_err_t)esp_tee_service_call(1, SS_PANICOR_TEE_INIT);
}

esp_err_t panicor_tee_bod_test(void)
{
    return (esp_err_t)esp_tee_service_call(1, SS_PANICOR_TEE_BOD_TEST);
}

esp_err_t panicor_tee_secure_version(uint32_t *out)
{
    return (esp_err_t)esp_tee_service_call(2, SS_PANICOR_TEE_SECURE_VERSION, out);
}

esp_err_t panicor_tee_bootloader_promote(void)
{
    FLASH_CALL(1, SS_PANICOR_TEE_BOOTLOADER_PROMOTE); /* erases and writes flash */
}

esp_err_t panicor_tee_att_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    FLASH_CALL(2, SS_PANICOR_TEE_ATT_PUBKEY, pub); /* may create the key: secure storage write */
}

esp_err_t panicor_tee_att_token(const uint8_t challenge[32], uint8_t *buf, size_t cap, size_t *len)
{
#if CONFIG_SECURE_TEE_ATTESTATION
    FLASH_CALL(6, SS_PSA_INITIAL_ATTEST_GET_TOKEN, challenge, (size_t)32, buf, cap, len); /* hashes the images */
#else
    return ESP_ERR_NOT_SUPPORTED;
#endif
}

esp_err_t panicor_tee_ik_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    /* The normal call (app-side mutex). Not the …_with_noniram_intr_disabled variant: it
     * bypasses that mutex and can enter the TEE while another task's call is in it. */
    return (esp_err_t)esp_tee_service_call(2, SS_PANICOR_TEE_IK_PUBKEY, pub);
}

esp_err_t panicor_tee_ik_certify(const uint8_t *tbs, size_t len, uint8_t sig[PANICOR_TEE_SIG_LEN])
{
    FLASH_CALL(4, SS_PANICOR_TEE_IK_CERTIFY, tbs, len, sig); /* reads EK / attestation key: secure storage */
}

#else

esp_err_t panicor_tee_init(void)
{
    return ESP_OK;
}

esp_err_t panicor_tee_bod_test(void)
{
    return ESP_ERR_NOT_SUPPORTED;
}

esp_err_t panicor_tee_att_pubkey(uint8_t pub[PANICOR_TEE_PUB_LEN])
{
    (void)pub;
    return ESP_ERR_NOT_SUPPORTED;
}

esp_err_t panicor_tee_secure_version(uint32_t *out)
{
    *out = 0;
    return ESP_ERR_NOT_SUPPORTED;
}

esp_err_t panicor_tee_bootloader_promote(void)
{
    return ESP_ERR_NOT_SUPPORTED;
}

esp_err_t panicor_tee_att_token(const uint8_t challenge[32], uint8_t *buf, size_t cap, size_t *len)
{
    (void)challenge;
    (void)buf;
    (void)cap;
    (void)len;
    return ESP_ERR_NOT_SUPPORTED;
}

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
