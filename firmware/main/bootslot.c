#include "bootslot.h"

#include <string.h>

#include "esp_flash.h"
#include "esp_flash_partitions.h"
#include "esp_private/esp_flash_internal.h"
#include "esp_log.h"
#include "psa/crypto.h"
#include "sdkconfig.h"
#include "spi_flash_mmap.h"

static const char *TAG = "bootslot";

static const esp_partition_t *region(uint32_t offset, esp_partition_subtype_t sub, const char *label)
{
    const esp_partition_t *p = esp_partition_find_first(ESP_PARTITION_TYPE_BOOTLOADER, sub, NULL);
    if (p == NULL && esp_partition_register_external(NULL, offset, ESP_BOOTLOADER_SIZE, label, ESP_PARTITION_TYPE_BOOTLOADER,
                                                     sub, &p) != ESP_OK) {
        return NULL;
    }
    return p;
}

const esp_partition_t *bootslot_primary(void)
{
    return region(ESP_PRIMARY_BOOTLOADER_OFFSET, ESP_PARTITION_SUBTYPE_BOOTLOADER_PRIMARY, "PrimaryBTLDR");
}

const esp_partition_t *bootslot_recovery(void)
{
#if CONFIG_BOOTLOADER_RECOVERY_ENABLE
    return region(CONFIG_BOOTLOADER_RECOVERY_OFFSET, ESP_PARTITION_SUBTYPE_BOOTLOADER_RECOVERY, "RecoveryBTLDR");
#else
    return NULL;
#endif
}

bool bootslot_hash(const esp_partition_t *p, uint32_t len, uint8_t out[32])
{
    static uint8_t buf[512];
    size_t olen = 0;
    psa_hash_operation_t c = PSA_HASH_OPERATION_INIT;
    bool ok = p != NULL && len <= p->size && psa_hash_setup(&c, PSA_ALG_SHA_256) == PSA_SUCCESS;
    for (uint32_t at = 0; ok && at < len; at += sizeof(buf)) {
        uint32_t n = len - at < sizeof(buf) ? len - at : sizeof(buf);
        ok = esp_partition_read(p, at, buf, n) == ESP_OK && psa_hash_update(&c, buf, n) == PSA_SUCCESS;
    }
    ok = ok && psa_hash_finish(&c, out, 32, &olen) == PSA_SUCCESS && olen == 32;
    psa_hash_abort(&c);
    return ok;
}

bool bootslot_copy(const esp_partition_t *dst, const esp_partition_t *src, uint32_t len, const uint8_t want[32])
{
    uint32_t span = (len + SPI_FLASH_SEC_SIZE - 1) / SPI_FLASH_SEC_SIZE * SPI_FLASH_SEC_SIZE;
    /* ESP-IDF guards the primary bootloader region against writes (SPI_FLASH_DANGEROUS_WRITE:
     * abort); esp_ota lifts the guard for its bootloader target the same way. Only around this
     * copy, then the guard is back. */
    bool guarded = dst->type == ESP_PARTITION_TYPE_BOOTLOADER;
    if (guarded) {
        esp_flash_set_dangerous_write_protection(esp_flash_default_chip, false);
    }
    bool ok = false;
    for (int attempt = 0; attempt < 2 && !ok; attempt++) {
        uint8_t got[32];
        ok = esp_partition_copy(dst, 0, src, 0, span) == ESP_OK && bootslot_hash(dst, len, got) &&
             memcmp(got, want, 32) == 0;
        if (!ok) {
            ESP_LOGE(TAG, "copy to %s failed or differs, attempt %d", dst->label, attempt + 1);
        }
    }
    if (guarded) {
        esp_flash_set_dangerous_write_protection(esp_flash_default_chip, true);
    }
    return ok;
}
