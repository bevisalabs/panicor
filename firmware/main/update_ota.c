#include "update.h"

#include <string.h>

#include "esp_app_desc.h"
#include "esp_bootloader_desc.h"
#include "esp_efuse.h"
#include "esp_efuse_table.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "mbedtls/platform_util.h"
#include "mbedtls/sha256.h"
#include "sdkconfig.h"

static const char *TAG = "update";

static struct {
    const esp_partition_t *part;
    esp_ota_handle_t h;
    bool open;
    uint32_t size;
    uint32_t written;
    uint32_t secure_version;
    uint8_t sha256[32];
    mbedtls_sha256_context sha;
} s;

static esp_timer_handle_t s_verify_timer;

/* The lowest secure version an image may have: the eFuse with anti-rollback, otherwise the
 * running image's (so a device never goes back to an older security version by update). */
static uint32_t min_secure_version(void)
{
    uint32_t running = esp_app_get_description()->secure_version;
#if CONFIG_BOOTLOADER_APP_ANTI_ROLLBACK
    uint32_t fuse = esp_efuse_read_secure_version();
    return fuse > running ? fuse : running;
#else
    return running;
#endif
}

void update_abort(void)
{
    if (s.open) {
        esp_ota_abort(s.h);
    }
    mbedtls_sha256_free(&s.sha);
    mbedtls_platform_zeroize(&s, sizeof(s));
}

uint8_t update_begin(const pc_update_begin_t *b)
{
    update_abort();
    const esp_partition_t *part = esp_ota_get_next_update_partition(NULL);
    if (part == NULL) {
        return PC_UPDATE_NO_SLOT;
    }
    if (b->size == 0 || b->size > part->size) {
        return PC_UPDATE_TOO_LARGE;
    }
    uint32_t min = min_secure_version();
    if (b->secure_version < min) {
        ESP_LOGW(TAG, "refused: secure version %lu < %lu", (unsigned long)b->secure_version, (unsigned long)min);
        return PC_UPDATE_OLDER_VERSION;
    }
    /* Sequential writes: the slot is erased sector by sector while the image arrives, so
     * BEGIN answers at once. */
    if (esp_ota_begin(part, OTA_WITH_SEQUENTIAL_WRITES, &s.h) != ESP_OK) {
        return PC_UPDATE_FLASH_ERROR;
    }
    s.open = true;
    s.part = part;
    s.size = b->size;
    s.secure_version = b->secure_version;
    memcpy(s.sha256, b->sha256, sizeof(s.sha256));
    mbedtls_sha256_init(&s.sha);
    if (mbedtls_sha256_starts(&s.sha, 0) != 0) {
        update_abort();
        return PC_UPDATE_FLASH_ERROR;
    }
    ESP_LOGI(TAG, "update: %lu bytes into %s, secure version %lu", (unsigned long)b->size, part->label,
             (unsigned long)b->secure_version);
    return PC_UPDATE_OK;
}

uint8_t update_write(uint32_t offset, const uint8_t *data, size_t len)
{
    if (!s.open) {
        return PC_UPDATE_NOT_NOW;
    }
    if (offset != s.written || len == 0 || len > s.size - s.written) {
        return PC_UPDATE_BAD_OFFSET;
    }
    if (mbedtls_sha256_update(&s.sha, data, len) != 0 || esp_ota_write(s.h, data, len) != ESP_OK) {
        return PC_UPDATE_FLASH_ERROR;
    }
    s.written += (uint32_t)len;
    return PC_UPDATE_OK;
}

uint32_t update_written(void)
{
    return s.written;
}

uint8_t update_finish(void)
{
    if (!s.open) {
        return PC_UPDATE_NOT_NOW;
    }
    if (s.written != s.size) {
        return PC_UPDATE_BAD_OFFSET;
    }
    uint8_t got[32];
    if (mbedtls_sha256_finish(&s.sha, got) != 0 || memcmp(got, s.sha256, sizeof(got)) != 0) {
        update_abort();
        return PC_UPDATE_HASH_MISMATCH;
    }
    /* Validates the image (format, chip, and with Secure Boot its signature against the
     * burnt digest: SECURE_SIGNED_ON_UPDATE). */
    esp_err_t err = esp_ota_end(s.h);
    s.open = false;
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "image rejected: %s", esp_err_to_name(err));
        update_abort();
        return err == ESP_ERR_OTA_VALIDATE_FAILED ? PC_UPDATE_IMAGE_REJECTED : PC_UPDATE_FLASH_ERROR;
    }
    esp_app_desc_t desc;
    if (esp_ota_get_partition_description(s.part, &desc) != ESP_OK || desc.secure_version != s.secure_version ||
        desc.secure_version < min_secure_version()) {
        ESP_LOGW(TAG, "image rejected: secure version does not match UPDATE_BEGIN");
        update_abort();
        return PC_UPDATE_IMAGE_REJECTED;
    }
    if (esp_ota_set_boot_partition(s.part) != ESP_OK) {
        update_abort();
        return PC_UPDATE_FLASH_ERROR;
    }
    ESP_LOGI(TAG, "update %s %s ready in %s", desc.project_name, desc.version, s.part->label);
    mbedtls_sha256_free(&s.sha);
    return PC_UPDATE_OK;
}

void update_reboot(void)
{
    esp_restart();
}

static void verify_timeout(void *arg)
{
    (void)arg;
    ESP_LOGE(TAG, "updated image not confirmed by a session: rolling back");
    esp_ota_mark_app_invalid_rollback_and_reboot();
}

static bool s_self_check_ok;

void update_boot_check(bool self_check_ok)
{
    s_self_check_ok = self_check_ok;
    esp_ota_img_states_t st;
    if (esp_ota_get_state_partition(esp_ota_get_running_partition(), &st) != ESP_OK ||
        st != ESP_OTA_IMG_PENDING_VERIFY) {
        return;
    }
    if (!self_check_ok) {
        ESP_LOGE(TAG, "updated image failed its self-check: rolling back");
        esp_ota_mark_app_invalid_rollback_and_reboot();
        return;
    }
    ESP_LOGW(TAG, "updated image pending verify: needs an accepted session within %d s", UPDATE_VERIFY_MS / 1000);
    const esp_timer_create_args_t a = {.callback = verify_timeout, .name = "update-verify"};
    if (esp_timer_create(&a, &s_verify_timer) != ESP_OK ||
        esp_timer_start_once(s_verify_timer, (uint64_t)UPDATE_VERIFY_MS * 1000) != ESP_OK) {
        esp_ota_mark_app_invalid_rollback_and_reboot();
    }
}

bool update_pending(void)
{
    esp_ota_img_states_t st;
    return esp_ota_get_state_partition(esp_ota_get_running_partition(), &st) == ESP_OK &&
           st == ESP_OTA_IMG_PENDING_VERIFY;
}

void update_session_ok(void)
{
    esp_ota_img_states_t st;
    if (esp_ota_get_state_partition(esp_ota_get_running_partition(), &st) != ESP_OK ||
        st != ESP_OTA_IMG_PENDING_VERIFY) {
        return;
    }
    if (s_verify_timer) {
        esp_timer_stop(s_verify_timer);
    }
    /* With BOOTLOADER_APP_ANTI_ROLLBACK this also burns the secure version eFuse. */
    esp_err_t err = esp_ota_mark_app_valid_cancel_rollback();
    ESP_LOGW(TAG, "updated image confirmed: %s", esp_err_to_name(err));
}

void update_fill_state(pc_update_state_t *s)
{
    const esp_app_desc_t *d = esp_app_get_description();
    strncpy(s->version, d->version, sizeof(s->version) - 1);
    strncpy(s->project, d->project_name, sizeof(s->project) - 1);
    s->app_secure_version = d->secure_version;
    size_t fuse = 0;
    esp_efuse_read_field_cnt(ESP_EFUSE_SECURE_VERSION, &fuse);
    s->efuse_secure_version = (uint32_t)fuse;
    const esp_bootloader_desc_t *bl = esp_bootloader_get_description();
    s->bootloader_version = bl ? bl->version : 0;
    s->pending = update_pending();
    s->self_check_ok = s_self_check_ok;
}
