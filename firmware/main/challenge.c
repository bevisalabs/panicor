#include "challenge.h"

#include <string.h>

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "mbedtls/platform_util.h"
#include "psa/crypto.h"
#include "usb_link.h"

static const char *TAG = "challenge";

/* Below the link (session) task, priority 5. */
#define SIGNER_PRIORITY 3

typedef enum { IDLE, QUEUED, SIGNING, DONE, FAILED } job_state_t;

static struct {
    SemaphoreHandle_t lock;
    TaskHandle_t task;
    mbedtls_pk_context *key;
    job_state_t state;
    uint8_t challenge[PC_CHALLENGE_LEN];
    uint8_t sig[PC_SIG_MAX];
    size_t sig_len;
} s;

static int sign(mbedtls_pk_context *key, const uint8_t c[PC_CHALLENGE_LEN], uint8_t *sig, size_t *len)
{
    uint8_t hash[32];
    size_t hlen = 0;
    psa_hash_operation_t h = PSA_HASH_OPERATION_INIT;
    int r = psa_hash_setup(&h, PSA_ALG_SHA_256) == PSA_SUCCESS &&
                    psa_hash_update(&h, (const uint8_t *)PC_CHALLENGE_DOMAIN, strlen(PC_CHALLENGE_DOMAIN)) == PSA_SUCCESS &&
                    psa_hash_update(&h, c, PC_CHALLENGE_LEN) == PSA_SUCCESS &&
                    psa_hash_finish(&h, hash, sizeof(hash), &hlen) == PSA_SUCCESS
                ? 0
                : -1;
    psa_hash_abort(&h);
    r = r ? r : mbedtls_pk_sign(key, MBEDTLS_MD_SHA256, hash, sizeof(hash), sig, PC_SIG_MAX, len);
    mbedtls_platform_zeroize(hash, sizeof(hash));
    return r;
}

static void signer_task(void *arg)
{
    (void)arg;
    for (;;) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        xSemaphoreTake(s.lock, portMAX_DELAY);
        if (s.state != QUEUED || !s.key) {
            xSemaphoreGive(s.lock);
            continue;
        }
        s.state = SIGNING;
        uint8_t c[PC_CHALLENGE_LEN], sig[PC_SIG_MAX];
        memcpy(c, s.challenge, sizeof(c));
        mbedtls_pk_context *key = s.key;
        xSemaphoreGive(s.lock);

        /* The key stays valid: challenge_end() waits while the state is SIGNING. */
        size_t len = 0;
        int r = sign(key, c, sig, &len);

        xSemaphoreTake(s.lock, portMAX_DELAY);
        if (r == 0 && len > 0 && len <= PC_SIG_MAX) {
            memcpy(s.sig, sig, len);
            s.sig_len = len;
            s.state = DONE;
        } else {
            ESP_LOGW(TAG, "signing failed: -0x%04x", (unsigned)-r);
            s.state = FAILED;
        }
        xSemaphoreGive(s.lock);
        usb_link_wake(); /* the session loop sends the RESPONSE */
    }
}

esp_err_t challenge_init(void)
{
    s.lock = xSemaphoreCreateMutex();
    if (!s.lock) {
        return ESP_ERR_NO_MEM;
    }
    return xTaskCreate(signer_task, "signer", 6144, NULL, SIGNER_PRIORITY, &s.task) == pdPASS ? ESP_OK
                                                                                              : ESP_ERR_NO_MEM;
}

void challenge_begin(mbedtls_pk_context *key)
{
    xSemaphoreTake(s.lock, portMAX_DELAY);
    s.key = key;
    s.state = IDLE;
    xSemaphoreGive(s.lock);
}

bool challenge_submit(const uint8_t c[PC_CHALLENGE_LEN])
{
    xSemaphoreTake(s.lock, portMAX_DELAY);
    bool ok = s.key && s.state == IDLE;
    if (ok) {
        memcpy(s.challenge, c, PC_CHALLENGE_LEN);
        s.state = QUEUED;
    }
    xSemaphoreGive(s.lock);
    if (ok) {
        xTaskNotifyGive(s.task);
    }
    return ok;
}

bool challenge_take(uint8_t sig[PC_SIG_MAX], size_t *len, bool *failed)
{
    xSemaphoreTake(s.lock, portMAX_DELAY);
    bool done = s.state == DONE;
    *failed = s.state == FAILED;
    if (done) {
        memcpy(sig, s.sig, s.sig_len);
        *len = s.sig_len;
    }
    if (done || *failed) {
        s.state = IDLE;
    }
    xSemaphoreGive(s.lock);
    return done;
}

void challenge_end(void)
{
    for (;;) {
        xSemaphoreTake(s.lock, portMAX_DELAY);
        if (s.state != SIGNING) {
            s.key = NULL;
            s.state = IDLE;
            mbedtls_platform_zeroize(s.challenge, sizeof(s.challenge));
            xSemaphoreGive(s.lock);
            return;
        }
        xSemaphoreGive(s.lock);
        vTaskDelay(pdMS_TO_TICKS(5));
    }
}
