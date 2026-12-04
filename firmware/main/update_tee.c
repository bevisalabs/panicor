#include "update_tee.h"

#include <string.h>

#include "esp_app_desc.h"
#include "esp_log.h"
#include "esp_partition.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "mbedtls/platform_util.h"
#include "psa/crypto.h"
#include "sdkconfig.h"
#include "update.h"

static const char *TAG = "update-tee";

#if CONFIG_SECURE_ENABLE_TEE

#include "esp_tee_ota_ops.h"
#include "panicor_tee.h"

/* esp_image_header_t (24 bytes) + esp_image_segment_header_t (8 bytes): the first segment
 * starts with the app descriptor (magic, secure_version, …). */
#define DESC_OFFSET 32
#define APP_DESC_MAGIC 0xABCD5432u
/* ESP-TEE writes through bootloader_flash_write: with flash encryption address and size
 * 32-byte aligned, the source 4-byte aligned. The 240-byte chunks are collected here and
 * written in whole blocks (short enough for the scheduler-suspended TEE call). */
#define WRITE_BLOCK 1024

static struct {
    bool open;
    uint32_t size, written, secure_version;
    uint8_t sha256[32];
    psa_hash_operation_t sha;
    uint8_t head[DESC_OFFSET + 8];
    size_t head_len;
    size_t buf_len; /* bytes in s_buf, at image offset written - buf_len */
} s;
static uint8_t s_buf[WRITE_BLOCK] __attribute__((aligned(4)));

/* Writes the collected bytes, the last block padded to 32 bytes with 0xFF (inside the slot,
 * after the image: the image check covers only the image). */
static uint8_t flush(void)
{
    if (s.buf_len == 0) {
        return PC_UPDATE_OK;
    }
    size_t n = (s.buf_len + 31) & ~(size_t)31;
    memset(s_buf + s.buf_len, 0xFF, n - s.buf_len);
    uint32_t at = s.written - (uint32_t)s.buf_len;
    esp_err_t err = esp_tee_ota_write(at, s_buf, n);
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "esp_tee_ota_write at %lu (%u bytes): %s (%d)", (unsigned long)at, (unsigned)n, esp_err_to_name(err),
                 (int)err);
        return PC_UPDATE_FLASH_ERROR;
    }
    s.buf_len = 0;
    return PC_UPDATE_OK;
}

static uint32_t tee_slot_size(void)
{
    const esp_partition_t *p =
        esp_partition_find_first(ESP_PARTITION_TYPE_APP, ESP_PARTITION_SUBTYPE_APP_TEE_0, NULL);
    return p ? p->size : 0;
}

void update_tee_abort(void)
{
    psa_hash_abort(&s.sha);
    mbedtls_platform_zeroize(&s, sizeof(s));
    mbedtls_platform_zeroize(s_buf, sizeof(s_buf));
}

uint8_t update_tee_begin(const pc_update_begin_t *b)
{
    update_tee_abort();
    uint32_t running = 0;
    if (panicor_tee_secure_version(&running) != ESP_OK) {
        /* A TEE from before this service (PLAN.md C46 step 4). It was built with the
         * configuration of an app at or below the running one (secure versions only rise), so
         * the running app's secure version is a floor at least as high as that TEE's. */
        running = esp_app_get_description()->secure_version;
        ESP_LOGW(TAG, "running TEE has no version service: floor = app secure version %lu", (unsigned long)running);
    }
    if (b->secure_version < running) {
        ESP_LOGW(TAG, "refused: TEE secure version %lu < %lu", (unsigned long)b->secure_version, (unsigned long)running);
        return PC_UPDATE_OLDER_VERSION;
    }
    uint32_t slot = tee_slot_size();
    if (slot == 0) {
        return PC_UPDATE_NO_SLOT;
    }
    if (b->size <= sizeof(s.head) || b->size > slot) {
        return PC_UPDATE_TOO_LARGE;
    }
    /* erases the passive TEE slot */
    int64_t t0 = esp_timer_get_time();
    esp_err_t err = esp_tee_ota_begin();
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "esp_tee_ota_begin: %s (%d)", esp_err_to_name(err), (int)err);
        return PC_UPDATE_FLASH_ERROR;
    }
    ESP_LOGI(TAG, "passive TEE slot erased in %lld ms", (long long)((esp_timer_get_time() - t0) / 1000));
    s.sha = psa_hash_operation_init();
    if (psa_hash_setup(&s.sha, PSA_ALG_SHA_256) != PSA_SUCCESS) {
        update_tee_abort();
        return PC_UPDATE_FLASH_ERROR;
    }
    s.open = true;
    s.size = b->size;
    s.secure_version = b->secure_version;
    memcpy(s.sha256, b->sha256, sizeof(s.sha256));
    ESP_LOGI(TAG, "TEE update: %lu bytes, secure version %lu", (unsigned long)b->size, (unsigned long)b->secure_version);
    return PC_UPDATE_OK;
}

uint8_t update_tee_write(uint32_t offset, const uint8_t *data, size_t len)
{
    if (!s.open) {
        return PC_UPDATE_NOT_NOW;
    }
    if (offset != s.written || len == 0 || len > s.size - s.written) {
        return PC_UPDATE_BAD_OFFSET;
    }
    if (s.head_len < sizeof(s.head)) {
        size_t n = sizeof(s.head) - s.head_len < len ? sizeof(s.head) - s.head_len : len;
        memcpy(s.head + s.head_len, data, n);
        s.head_len += n;
    }
    if (psa_hash_update(&s.sha, data, len) != PSA_SUCCESS) {
        return PC_UPDATE_FLASH_ERROR;
    }
    while (len > 0) {
        size_t n = sizeof(s_buf) - s.buf_len < len ? sizeof(s_buf) - s.buf_len : len;
        memcpy(s_buf + s.buf_len, data, n);
        s.buf_len += n;
        s.written += (uint32_t)n;
        data += n;
        len -= n;
        if (s.buf_len == sizeof(s_buf)) {
            uint8_t st = flush();
            if (st != PC_UPDATE_OK) {
                return st;
            }
        }
    }
    return PC_UPDATE_OK;
}

uint32_t update_tee_written(void)
{
    return s.written;
}

uint8_t update_tee_finish(void)
{
    if (!s.open) {
        return PC_UPDATE_NOT_NOW;
    }
    if (s.written != s.size) {
        return PC_UPDATE_BAD_OFFSET;
    }
    uint8_t st = flush();
    if (st != PC_UPDATE_OK) {
        update_tee_abort();
        return st;
    }
    uint8_t got[32];
    size_t glen = 0;
    if (psa_hash_finish(&s.sha, got, sizeof(got), &glen) != PSA_SUCCESS || memcmp(got, s.sha256, sizeof(got)) != 0) {
        update_tee_abort();
        return PC_UPDATE_HASH_MISMATCH;
    }
    const uint8_t *d = s.head + DESC_OFFSET;
    uint32_t magic = (uint32_t)d[0] | (uint32_t)d[1] << 8 | (uint32_t)d[2] << 16 | (uint32_t)d[3] << 24;
    uint32_t sv = (uint32_t)d[4] | (uint32_t)d[5] << 8 | (uint32_t)d[6] << 16 | (uint32_t)d[7] << 24;
    if (s.head[0] != 0xE9 || magic != APP_DESC_MAGIC || sv != s.secure_version) {
        ESP_LOGW(TAG, "TEE image rejected: no app descriptor or its secure version differs from UPDATE_BEGIN_TEE");
        update_tee_abort();
        return PC_UPDATE_IMAGE_REJECTED;
    }
    ESP_LOGW(TAG, "TEE image received (secure version %lu): switching after the answer", (unsigned long)sv);
    return PC_UPDATE_OK;
}

void update_tee_reboot(void)
{
    /* Verifies the image (format, hash, with Secure Boot its signature), marks it NEW and
     * restarts; returns only on failure. */
    esp_err_t err = esp_tee_ota_end();
    ESP_LOGE(TAG, "TEE image not installed: %s; the old TEE stays", esp_err_to_name(err));
    esp_restart();
}

#else

uint8_t update_tee_begin(const pc_update_begin_t *b)
{
    (void)b;
    (void)TAG;
    return PC_UPDATE_NO_SLOT;
}

uint8_t update_tee_write(uint32_t offset, const uint8_t *data, size_t len)
{
    (void)offset;
    (void)data;
    (void)len;
    return PC_UPDATE_NOT_NOW;
}

uint8_t update_tee_finish(void)
{
    return PC_UPDATE_NOT_NOW;
}

void update_tee_abort(void)
{
}

uint32_t update_tee_written(void)
{
    return 0;
}

void update_tee_reboot(void)
{
    esp_restart();
}

#endif
