/* Firmware update stub for the linux interop build (PLAN.md C29): the real session code
 * drives it; the image is kept in RAM, checked like on the chip as far as possible (size,
 * SHA-256, ESP image magic, app description, secure version), and written to
 * $PANICOR_SIM_UPDATE_OUT on success. "Reboot" ends the process (exit code 0); the test
 * restarts the device with the same emulated flash ($PANICOR_SIM_FLASH).
 *   PANICOR_SIM_SLOT_SIZE        update slot size (default 0x1C0000)
 *   PANICOR_SIM_SECURE_VERSION   secure version of the "running" image (default 0)
 *   PANICOR_SIM_PENDING          set: this boot is a freshly updated image
 *   PANICOR_SIM_BOOTLOADER_VERSION  version of the "running" bootloader (default 1)
 *   PANICOR_SIM_BOOTLOADER_OUT   a bootloader update is written there (and checked like on the
 *                                chip: magic 0xE9, bootloader description 0x50 + version) */
#include "update.h"
#include "pc_version.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "esp_log.h"
#include "pcrypto.h"

static const char *TAG = "update-sim";

static uint8_t *s_img;
static uint32_t s_size, s_written, s_secver;
static bool s_bootloader;
static bool s_pending;
static uint8_t s_sha[32];

static uint32_t env_u32(const char *name, uint32_t def)
{
    const char *v = getenv(name);
    return v ? (uint32_t)strtoul(v, NULL, 0) : def;
}

static uint32_t le32(const uint8_t *b)
{
    return (uint32_t)b[0] | ((uint32_t)b[1] << 8) | ((uint32_t)b[2] << 16) | ((uint32_t)b[3] << 24);
}

void update_abort(void)
{
    free(s_img);
    s_img = NULL;
    s_size = s_written = 0;
}

static uint8_t begin(const pc_update_begin_t *b, bool bootloader);

uint8_t update_begin(const pc_update_begin_t *b)
{
    return begin(b, false);
}

/* No TEE on the linux target (PLAN.md C46): like a firmware without ESP-TEE. */
uint8_t update_begin_tee(const pc_update_begin_t *b)
{
    (void)b;
    return PC_UPDATE_NO_SLOT;
}

uint8_t update_begin_bootloader(const pc_update_begin_t *b)
{
    if (s_pending) {
        return PC_UPDATE_NOT_NOW;
    }
    if (b->size == 0 || b->size > 0x10000) {
        return PC_UPDATE_TOO_LARGE;
    }
    if (b->secure_version < env_u32("PANICOR_SIM_BOOTLOADER_VERSION", 1)) {
        return PC_UPDATE_OLDER_VERSION;
    }
    return begin(b, true);
}

static uint8_t begin(const pc_update_begin_t *b, bool bootloader)
{
    update_abort();
    if (b->size == 0 || b->size > env_u32("PANICOR_SIM_SLOT_SIZE", 0x1C0000)) {
        return PC_UPDATE_TOO_LARGE;
    }
    if (!bootloader && b->secure_version < env_u32("PANICOR_SIM_SECURE_VERSION", 0)) {
        return PC_UPDATE_OLDER_VERSION;
    }
    s_img = malloc(b->size);
    if (!s_img) {
        return PC_UPDATE_FLASH_ERROR;
    }
    s_size = b->size;
    s_secver = b->secure_version;
    s_bootloader = bootloader;
    memcpy(s_sha, b->sha256, sizeof(s_sha));
    ESP_LOGI(TAG, "update: %u bytes, secure version %u", (unsigned)s_size, (unsigned)s_secver);
    return PC_UPDATE_OK;
}

uint8_t update_write(uint32_t offset, const uint8_t *data, size_t len)
{
    if (!s_img) {
        return PC_UPDATE_NOT_NOW;
    }
    if (offset != s_written || len == 0 || len > s_size - s_written) {
        return PC_UPDATE_BAD_OFFSET;
    }
    memcpy(s_img + s_written, data, len);
    s_written += (uint32_t)len;
    return PC_UPDATE_OK;
}

uint32_t update_written(void)
{
    return s_written;
}

uint8_t update_finish(void)
{
    if (!s_img) {
        return PC_UPDATE_NOT_NOW;
    }
    if (s_written != s_size) {
        return PC_UPDATE_BAD_OFFSET;
    }
    uint8_t got[32];
    if (pc_sha256(s_img, s_size, got) != ESP_OK || memcmp(got, s_sha, sizeof(got)) != 0) {
        update_abort();
        return PC_UPDATE_HASH_MISMATCH;
    }
    /* esp_image_header_t magic 0xE9, first segment header (8 bytes), esp_app_desc_t at 32:
     * magic 0xABCD5432, secure_version. */
    if (s_bootloader) {
        /* esp_bootloader_desc_t at 32: magic byte 0x50, version at 36 */
        if (s_size < 40 || s_img[0] != 0xE9 || s_img[32] != 0x50 || le32(s_img + 36) != s_secver) {
            ESP_LOGW(TAG, "bootloader rejected (format or version)");
            update_abort();
            return PC_UPDATE_IMAGE_REJECTED;
        }
        const char *bo = getenv("PANICOR_SIM_BOOTLOADER_OUT");
        FILE *f = bo ? fopen(bo, "wb") : NULL;
        if (!f || fwrite(s_img, 1, s_size, f) != s_size) {
            if (f) {
                fclose(f);
            }
            update_abort();
            return PC_UPDATE_FLASH_ERROR;
        }
        fclose(f);
        ESP_LOGW(TAG, "bootloader %u installed", (unsigned)s_secver);
        return PC_UPDATE_OK;
    }
    if (s_size < 40 || s_img[0] != 0xE9 || le32(s_img + 32) != 0xABCD5432u || le32(s_img + 36) != s_secver) {
        ESP_LOGW(TAG, "image rejected (format or secure version)");
        update_abort();
        return PC_UPDATE_IMAGE_REJECTED;
    }
    /* No downgrade (PLAN.md C44), as update_ota.c: the image's build (version at 48) against the
     * running one (PANICOR_SIM_VERSION). */
    const char *run = getenv("PANICOR_SIM_VERSION");
    uint32_t running = run ? pc_fw_build(run, strlen(run)) : 0;
    uint32_t next = s_size >= 80 ? pc_fw_build((const char *)s_img + 48, 32) : 0;
    if (!pc_fw_update_allowed(running, next)) {
        ESP_LOGW(TAG, "image rejected: build %u older than %u", (unsigned)next, (unsigned)running);
        update_abort();
        return PC_UPDATE_OLDER_VERSION;
    }
    const char *out = getenv("PANICOR_SIM_UPDATE_OUT");
    if (out) {
        FILE *f = fopen(out, "wb");
        if (!f || fwrite(s_img, 1, s_size, f) != s_size) {
            if (f) {
                fclose(f);
            }
            update_abort();
            return PC_UPDATE_FLASH_ERROR;
        }
        fclose(f);
    }
    ESP_LOGI(TAG, "update ready (%u bytes)", (unsigned)s_size);
    return PC_UPDATE_OK;
}

void update_reboot(void)
{
    ESP_LOGW(TAG, "reboot into the updated image");
    fflush(NULL);
    _exit(0);
}


static bool s_self_check_ok;

void update_boot_check(bool self_check_ok)
{
    s_self_check_ok = self_check_ok;
    s_pending = getenv("PANICOR_SIM_PENDING") != NULL;
    if (s_pending) {
        ESP_LOGW(TAG, "updated image pending verify (self-check %s)", self_check_ok ? "ok" : "FAILED");
    }
}

bool update_pending(void)
{
    return s_pending;
}

void update_session_ok(void)
{
    if (s_pending) {
        s_pending = false;
        ESP_LOGW(TAG, "updated image confirmed");
    }
}

void update_fill_state(pc_update_state_t *s)
{
    strncpy(s->version, "sim", sizeof(s->version) - 1);
    const char *v = getenv("PANICOR_SIM_VERSION");
    if (v) {
        strncpy(s->version, v, sizeof(s->version) - 1);
    }
    strncpy(s->project, "panicor", sizeof(s->project) - 1);
    s->app_secure_version = env_u32("PANICOR_SIM_SECURE_VERSION", 0);
    s->efuse_secure_version = env_u32("PANICOR_SIM_SECURE_VERSION", 0);
    s->bootloader_version = update_bootloader_version();
    s->pending = s_pending;
    s->self_check_ok = s_self_check_ok;
}

uint32_t update_bootloader_version(void)
{
    return env_u32("PANICOR_SIM_BOOTLOADER_VERSION", 1);
}
