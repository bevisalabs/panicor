#include "update.h"

#include <string.h>

#include "esp_app_desc.h"
#include "esp_bootloader_desc.h"
#include "esp_efuse.h"
#include "esp_efuse_table.h"
#include "esp_flash_partitions.h"
#include "spi_flash_mmap.h"
#include "esp_partition.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "mbedtls/platform_util.h"
#include "psa/crypto.h"
#include "sdkconfig.h"

static const char *TAG = "update";

static struct {
    const esp_partition_t *part;
    esp_ota_handle_t h;
    bool open;
    uint32_t size;
    uint32_t written;
    uint32_t secure_version; /* bootloader update: the bootloader version */
    bool bootloader;
    const esp_partition_t *primary; /* bootloader update: the primary bootloader (H2 0x0, C5 0x2000) */
    uint8_t sha256[32];
    psa_hash_operation_t sha;
} s;

/* The bootloader region (ESP_PRIMARY_BOOTLOADER_OFFSET up to the partition table) as a partition. */
static const esp_partition_t *primary_bootloader(void)
{
    const esp_partition_t *p =
        esp_partition_find_first(ESP_PARTITION_TYPE_BOOTLOADER, ESP_PARTITION_SUBTYPE_BOOTLOADER_PRIMARY, NULL);
    if (p == NULL &&
        esp_partition_register_external(NULL, ESP_PRIMARY_BOOTLOADER_OFFSET, ESP_BOOTLOADER_SIZE, "PrimaryBTLDR",
                                        ESP_PARTITION_TYPE_BOOTLOADER, ESP_PARTITION_SUBTYPE_BOOTLOADER_PRIMARY,
                                        &p) != ESP_OK) {
        return NULL;
    }
    return p;
}

/* The version of the bootloader in flash. Not esp_bootloader_get_description(): in an app that
 * returns the app's own compiled-in copy (CONFIG_BOOTLOADER_PROJECT_VER of the app's build),
 * not what is at offset 0. */
uint32_t update_bootloader_version(void)
{
    esp_bootloader_desc_t d;
    return esp_ota_get_bootloader_description(NULL, &d) == ESP_OK && d.magic_byte == ESP_BOOTLOADER_DESC_MAGIC_BYTE
               ? d.version
               : 0;
}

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
    psa_hash_abort(&s.sha);
    mbedtls_platform_zeroize(&s, sizeof(s));
}

static uint8_t begin(const pc_update_begin_t *b, bool bootloader)
{
    update_abort();
    const esp_partition_t *part = esp_ota_get_next_update_partition(NULL);
    if (part == NULL) {
        return PC_UPDATE_NO_SLOT;
    }
    const esp_partition_t *primary = NULL;
    if (bootloader) {
        /* The passive app slot is the staging area: only while the running app is
         * confirmed (it is the only one needed from now on). */
        if (update_pending()) {
            return PC_UPDATE_NOT_NOW;
        }
        primary = primary_bootloader();
        if (primary == NULL) {
            return PC_UPDATE_NO_SLOT;
        }
        if (b->size == 0 || b->size > primary->size) {
            return PC_UPDATE_TOO_LARGE;
        }
        if (b->secure_version < update_bootloader_version()) {
            ESP_LOGW(TAG, "refused: bootloader version %lu < %lu", (unsigned long)b->secure_version,
                     (unsigned long)update_bootloader_version());
            return PC_UPDATE_OLDER_VERSION;
        }
    } else {
        if (b->size == 0 || b->size > part->size) {
            return PC_UPDATE_TOO_LARGE;
        }
        uint32_t min = min_secure_version();
        if (b->secure_version < min) {
            ESP_LOGW(TAG, "refused: secure version %lu < %lu", (unsigned long)b->secure_version, (unsigned long)min);
            return PC_UPDATE_OLDER_VERSION;
        }
    }
    /* Sequential writes: the slot is erased sector by sector while the image arrives, so
     * BEGIN answers at once. */
    if (esp_ota_begin(part, OTA_WITH_SEQUENTIAL_WRITES, &s.h) != ESP_OK) {
        return PC_UPDATE_FLASH_ERROR;
    }
    s.open = true;
    /* A bootloader is verified as one (with Secure Boot: its signature) in the staging slot
     * and copied over offset 0 only after that. */
    if (bootloader && esp_ota_set_final_partition(s.h, primary, false) != ESP_OK) {
        update_abort();
        return PC_UPDATE_FLASH_ERROR;
    }
    s.bootloader = bootloader;
    s.primary = primary;
    s.part = part;
    s.size = b->size;
    s.secure_version = b->secure_version;
    memcpy(s.sha256, b->sha256, sizeof(s.sha256));
    s.sha = psa_hash_operation_init();
    if (psa_hash_setup(&s.sha, PSA_ALG_SHA_256) != PSA_SUCCESS) {
        update_abort();
        return PC_UPDATE_FLASH_ERROR;
    }
    ESP_LOGI(TAG, "update (%s): %lu bytes into %s, version %lu", bootloader ? "bootloader" : "app",
             (unsigned long)b->size, part->label, (unsigned long)b->secure_version);
    return PC_UPDATE_OK;
}

uint8_t update_begin(const pc_update_begin_t *b)
{
    return begin(b, false);
}

uint8_t update_begin_bootloader(const pc_update_begin_t *b)
{
    return begin(b, true);
}

/* SHA-256 over the first `len` bytes of `p` (decrypted reads with flash encryption). */
static bool region_matches(const esp_partition_t *p, uint32_t len, const uint8_t want[32])
{
    static uint8_t buf[512];
    uint8_t got[32];
    size_t glen = 0;
    psa_hash_operation_t c = PSA_HASH_OPERATION_INIT;
    bool ok = psa_hash_setup(&c, PSA_ALG_SHA_256) == PSA_SUCCESS;
    for (uint32_t at = 0; ok && at < len; at += sizeof(buf)) {
        uint32_t n = len - at < sizeof(buf) ? len - at : sizeof(buf);
        ok = esp_partition_read(p, at, buf, n) == ESP_OK && psa_hash_update(&c, buf, n) == PSA_SUCCESS;
    }
    ok = ok && psa_hash_finish(&c, got, sizeof(got), &glen) == PSA_SUCCESS && memcmp(got, want, 32) == 0;
    psa_hash_abort(&c);
    return ok;
}

/* The checked bootloader in the staging slot goes over the primary bootloader. A power loss during the
 * copy (about half a second) leaves no bootable bootloader: the H2 has no recovery
 * bootloader in ROM (PLAN.md C30c, risk accepted). Read back and copied a second time once if
 * the read-back differs. */
static uint8_t install_bootloader(void)
{
    esp_bootloader_desc_t desc;
    if (esp_ota_get_bootloader_description(s.part, &desc) != ESP_OK || desc.magic_byte != ESP_BOOTLOADER_DESC_MAGIC_BYTE ||
        desc.version != s.secure_version || desc.version < update_bootloader_version()) {
        ESP_LOGW(TAG, "bootloader rejected: version does not match UPDATE_BEGIN_BOOTLOADER");
        return PC_UPDATE_IMAGE_REJECTED;
    }
    uint32_t len = (s.size + SPI_FLASH_SEC_SIZE - 1) / SPI_FLASH_SEC_SIZE * SPI_FLASH_SEC_SIZE;
    for (int attempt = 0; attempt < 2; attempt++) {
        ESP_LOGW(TAG, "writing the bootloader (version %lu): keep the power on", (unsigned long)desc.version);
        if (esp_partition_copy(s.primary, 0, s.part, 0, len) == ESP_OK && region_matches(s.primary, s.size, s.sha256)) {
            ESP_LOGW(TAG, "bootloader %lu installed", (unsigned long)desc.version);
            return PC_UPDATE_OK;
        }
        ESP_LOGE(TAG, "bootloader copy failed or differs, attempt %d", attempt + 1);
    }
    return PC_UPDATE_FLASH_ERROR;
}

uint8_t update_write(uint32_t offset, const uint8_t *data, size_t len)
{
    if (!s.open) {
        return PC_UPDATE_NOT_NOW;
    }
    if (offset != s.written || len == 0 || len > s.size - s.written) {
        return PC_UPDATE_BAD_OFFSET;
    }
    if (psa_hash_update(&s.sha, data, len) != PSA_SUCCESS || esp_ota_write(s.h, data, len) != ESP_OK) {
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
    size_t glen = 0;
    if (psa_hash_finish(&s.sha, got, sizeof(got), &glen) != PSA_SUCCESS || memcmp(got, s.sha256, sizeof(got)) != 0) {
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
    if (s.bootloader) {
        uint8_t st = install_bootloader();
        return st;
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
    return PC_UPDATE_OK;
}

void update_reboot(void)
{
    esp_restart();
}

/* Returns only when there is nothing to roll back to (no other valid image, e.g. its slot
 * was overwritten by a later update): this image is then the only one and stays. */
static void roll_back(const char *why)
{
    ESP_LOGE(TAG, "%s: rolling back", why);
    esp_err_t err = esp_ota_mark_app_invalid_rollback_and_reboot();
    ESP_LOGE(TAG, "rollback impossible (%s): no other valid image, this one stays pending until a session confirms it",
             esp_err_to_name(err));
}

static void verify_timeout(void *arg)
{
    (void)arg;
    roll_back("updated image not confirmed by a session");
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
        roll_back("updated image failed its self-check");
        return;
    }
    ESP_LOGW(TAG, "updated image pending verify: needs an accepted session within %d s", UPDATE_VERIFY_MS / 1000);
    const esp_timer_create_args_t a = {.callback = verify_timeout, .name = "update-verify"};
    if (esp_timer_create(&a, &s_verify_timer) != ESP_OK ||
        esp_timer_start_once(s_verify_timer, (uint64_t)UPDATE_VERIFY_MS * 1000) != ESP_OK) {
        roll_back("no timer for the confirmation window");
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
    s->bootloader_version = update_bootloader_version();
    s->pending = update_pending();
    s->self_check_ok = s_self_check_ok;
}
