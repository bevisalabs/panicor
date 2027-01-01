#include "secfuse.h"

#include <string.h>

#include "bootslot.h"
#include "panicor_tee.h"
#include "esp_bootloader_desc.h"
#include "esp_efuse.h"
#include "esp_efuse_table.h"
#include "esp_flash_encrypt.h"
#include "esp_flash_partitions.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_rom_caps.h"
#include "esp_secure_boot.h"
#include "sdkconfig.h"
#include "soc/soc_caps.h"
#include "spi_flash_mmap.h"

/* The field names below exist on the ESP32-C5 (eFuse table of ESP-IDF release/v6.1). */
#if CONFIG_IDF_TARGET_ESP32C5
#define HAVE_SCA 1
#endif
#if SOC_RECOVERY_BOOTLOADER_SUPPORTED && CONFIG_IDF_TARGET_ESP32C5
#define HAVE_RECOVERY 1
#endif
#if SOC_BOOTLOADER_ANTI_ROLLBACK_SUPPORTED && CONFIG_IDF_TARGET_ESP32C5
#define HAVE_ARB 1
#endif
#if CONFIG_IDF_TARGET_ESP32C5
#define HAVE_C45 1 /* fast wake, ROM print, secure download, soft JTAG fields */
#endif

#if defined(HAVE_SCA) || defined(HAVE_RECOVERY) || defined(HAVE_ARB) || defined(HAVE_C45)
static uint32_t field(const esp_efuse_desc_t *f[])
{
    uint32_t v = 0;
    int bits = esp_efuse_get_field_size(f);
    if (bits > 0 && bits <= 32) {
        esp_efuse_read_field_blob(f, &v, (size_t)bits);
    }
    return v;
}
#endif

#if HAVE_ARB
static uint8_t arb_bits(void)
{
    return (uint8_t)((field(ESP_EFUSE_BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION_LO) & 0x7u) |
                     ((field(ESP_EFUSE_BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION_HI) & 0x1u) << 3));
}
#endif

void secfuse_view(pc_harden_view_t *v)
{
    memset(v, 0, sizeof(*v));
    v->secure_boot_en = esp_secure_boot_enabled();
    v->flash_enc_on = esp_efuse_is_flash_encryption_enabled();
#if HAVE_SCA
    v->sca_supported = true;
    v->sca_locked = esp_efuse_read_field_bit(ESP_EFUSE_WR_DIS_SEC_DPA_LEVEL);
    v->dpa_level = (uint8_t)field(ESP_EFUSE_SEC_DPA_LEVEL);
    v->xts_pseudo_level = (uint8_t)field(ESP_EFUSE_XTS_DPA_PSEUDO_LEVEL);
    v->xts_clk = esp_efuse_read_field_bit(ESP_EFUSE_XTS_DPA_CLK_ENABLE);
    v->ecc_const_time = esp_efuse_read_field_bit(ESP_EFUSE_ECC_FORCE_CONST_TIME);
#endif
#if HAVE_RECOVERY
    v->recovery_supported = true;
    v->recovery_sector = (uint16_t)field(ESP_EFUSE_RECOVERY_BOOTLOADER_FLASH_SECTOR);
#endif
#if HAVE_ARB
    v->arb_supported = true;
    v->arb_en = esp_efuse_read_field_bit(ESP_EFUSE_BOOTLOADER_ANTI_ROLLBACK_EN);
    v->arb_efuse_version = pc_arb_version(arb_bits());
    esp_bootloader_desc_t d;
    if (esp_ota_get_bootloader_description(NULL, &d) == ESP_OK && d.magic_byte == ESP_BOOTLOADER_DESC_MAGIC_BYTE) {
        v->running_bl_version = d.secure_version;
    }
#endif
#if HAVE_C45
    v->fast_wake_supported = ESP_ROM_SUPPORT_SECURE_BOOT_FAST_WAKEUP;
    v->fast_wake_disabled = esp_efuse_read_field_bit(ESP_EFUSE_SECURE_BOOT_DISABLE_FAST_WAKE);
    v->usb_rom_print_off = esp_efuse_read_field_bit(ESP_EFUSE_DIS_USB_SERIAL_JTAG_ROM_PRINT);
    v->uart_print = (uint8_t)field(ESP_EFUSE_UART_PRINT_CONTROL);
    v->download_off = esp_efuse_read_field_bit(ESP_EFUSE_DIS_DOWNLOAD_MODE);
    v->secure_download = esp_efuse_read_field_bit(ESP_EFUSE_ENABLE_SECURITY_DOWNLOAD);
    v->usb_jtag_off = esp_efuse_read_field_bit(ESP_EFUSE_DIS_USB_JTAG);
    v->pad_jtag_off = esp_efuse_read_field_bit(ESP_EFUSE_DIS_PAD_JTAG);
#endif
}

const esp_partition_t *secfuse_recovery_active(void)
{
#if HAVE_RECOVERY && CONFIG_BOOTLOADER_RECOVERY_ENABLE
    if (field(ESP_EFUSE_RECOVERY_BOOTLOADER_FLASH_SECTOR) == CONFIG_BOOTLOADER_RECOVERY_OFFSET / SPI_FLASH_SEC_SIZE) {
        return bootslot_recovery();
    }
#endif
    return NULL;
}

/* A bootloader description the ROM would accept: readable, and with bootloader anti-rollback
 * on, its secure version at least the eFuse value. */
static bool bootable(const esp_partition_t *p, esp_bootloader_desc_t *d)
{
    if (esp_ota_get_bootloader_description(p, d) != ESP_OK || d->magic_byte != ESP_BOOTLOADER_DESC_MAGIC_BYTE) {
        return false;
    }
#if HAVE_ARB
    if (esp_efuse_read_field_bit(ESP_EFUSE_BOOTLOADER_ANTI_ROLLBACK_EN) &&
        d->secure_version < pc_arb_version(arb_bits())) {
        return false;
    }
#endif
    return true;
}

bool secfuse_primary_bootable(void)
{
    esp_bootloader_desc_t d;
    return bootable(NULL, &d);
}

bool secfuse_heal_bootloader(void)
{
#if HAVE_RECOVERY && CONFIG_BOOTLOADER_RECOVERY_ENABLE
    static const char *HTAG = "secfuse";
    const esp_partition_t *rec = secfuse_recovery_active();
    const esp_partition_t *prim = bootslot_primary();
    esp_bootloader_desc_t d;
    if (rec == NULL || prim == NULL || bootable(NULL, &d)) {
        return false; /* no recovery slot in use, or the primary is fine */
    }
    if (!bootable(rec, &d)) {
        ESP_LOGE(HTAG, "neither the primary nor the recovery bootloader is bootable");
        return false;
    }
    ESP_LOGW(HTAG, "primary bootloader broken, running the recovery bootloader %lu: repairing the primary",
             (unsigned long)d.version);
#if CONFIG_SECURE_ENABLE_TEE
    /* only the TEE may write the primary (PLAN.md C46 step 6b) */
    esp_err_t err = panicor_tee_bootloader_promote();
    if (err != ESP_OK) {
        ESP_LOGE(HTAG, "repairing the primary bootloader failed: %s (the recovery copy still boots)", esp_err_to_name(err));
        return false;
    }
#else
    uint8_t want[32];
    if (!bootslot_hash(rec, ESP_BOOTLOADER_SIZE, want) || !bootslot_copy(prim, rec, ESP_BOOTLOADER_SIZE, want)) {
        ESP_LOGE(HTAG, "repairing the primary bootloader failed (the recovery copy still boots)");
        return false;
    }
#endif
    ESP_LOGW(HTAG, "primary bootloader repaired from the recovery copy");
    return true;
#else
    return false;
#endif
}

bool secfuse_bootloader_allowed(uint8_t secure_version)
{
    pc_harden_view_t v;
    secfuse_view(&v);
    return pc_harden_bootloader_ok(&v, secure_version);
}

#if CONFIG_PANICOR_HARDEN_EFUSES

static const char *TAG = "secfuse";

/* Burn the bits of `target` that are not set yet (eFuse bits only go from 0 to 1). */
static esp_err_t raise(const esp_efuse_desc_t *f[], uint32_t target)
{
    uint32_t add = target & ~field(f);
    int bits = esp_efuse_get_field_size(f);
    if (add == 0 || bits <= 0) {
        return ESP_OK;
    }
    return esp_efuse_write_field_blob(f, &add, (size_t)bits);
}

static pc_harden_policy_t policy(void)
{
    pc_harden_policy_t p = {0};
    p.dpa_level = CONFIG_PANICOR_HARDEN_DPA_LEVEL;
    p.xts_pseudo_level = CONFIG_PANICOR_HARDEN_XTS_PSEUDO_LEVEL;
#if CONFIG_BOOTLOADER_RECOVERY_ENABLE
    p.recovery_sector = (uint16_t)(CONFIG_BOOTLOADER_RECOVERY_OFFSET / SPI_FLASH_SEC_SIZE);
#endif
#if CONFIG_BOOTLOADER_ANTI_ROLLBACK_ENABLE
    p.anti_rollback = true;
#endif
#ifdef CONFIG_PANICOR_HARDEN_NO_FAST_WAKE
    p.no_fast_wake = true;
#endif
#ifdef CONFIG_PANICOR_HARDEN_ROM_PRINT_OFF
    p.rom_print_off = true;
#endif
#ifdef CONFIG_PANICOR_HARDEN_SECURE_DOWNLOAD
    p.secure_download = true;
#endif
#ifdef CONFIG_PANICOR_HARDEN_JTAG_OFF
    p.jtag_off = true;
#endif
    return p;
}

#if HAVE_SCA
static void side_channel(const pc_harden_plan_t *p)
{
    if (p->sca_burn) {
        ESP_LOGW(TAG, "burning side-channel eFuses: DPA level %u, XTS pseudo rounds %u, XTS clock %d, ECC constant time %d",
                 p->dpa_level, p->xts_pseudo_level, p->xts_clk, p->ecc_const_time);
        esp_efuse_batch_write_begin();
        esp_err_t err = ESP_OK;
        if (p->dpa_level) {
            err = raise(ESP_EFUSE_SEC_DPA_LEVEL, p->dpa_level);
        }
        if (err == ESP_OK && p->xts_pseudo_level) {
            err = raise(ESP_EFUSE_XTS_DPA_PSEUDO_LEVEL, p->xts_pseudo_level);
        }
        if (err == ESP_OK && p->xts_clk) {
            err = esp_efuse_write_field_bit(ESP_EFUSE_XTS_DPA_CLK_ENABLE);
        }
        if (err == ESP_OK && p->ecc_const_time) {
            err = esp_efuse_write_field_bit(ESP_EFUSE_ECC_FORCE_CONST_TIME);
        }
        if (err != ESP_OK) {
            esp_efuse_batch_write_cancel();
            ESP_LOGE(TAG, "side-channel eFuses: %s; not write-protected", esp_err_to_name(err));
            return;
        }
        err = esp_efuse_batch_write_commit();
        if (err != ESP_OK) {
            ESP_LOGE(TAG, "side-channel eFuses: commit %s; not write-protected", esp_err_to_name(err));
            return;
        }
    }
    /* Write protection only when every value has verifiably reached its target. */
    pc_harden_view_t now;
    secfuse_view(&now);
    pc_harden_policy_t pol = policy();
    pc_harden_plan_t again;
    pc_harden_decide(&now, &pol, &again);
    if (again.sca_burn) {
        ESP_LOGE(TAG, "side-channel eFuses did not reach their values; not write-protected");
        return;
    }
    if (p->sca_lock) {
        esp_err_t err = esp_efuse_write_field_bit(ESP_EFUSE_WR_DIS_SEC_DPA_LEVEL);
        ESP_LOGW(TAG, "side-channel eFuses write-protected: %s", esp_err_to_name(err));
    }
}
#endif

#if HAVE_RECOVERY && CONFIG_BOOTLOADER_RECOVERY_ENABLE
static void recovery(const pc_harden_plan_t *p)
{
    const esp_partition_t *prim = bootslot_primary();
    const esp_partition_t *rec = bootslot_recovery();
    uint8_t want[32];
    if (prim == NULL || rec == NULL || !bootslot_hash(prim, ESP_BOOTLOADER_SIZE, want)) {
        ESP_LOGE(TAG, "recovery bootloader: regions not available");
        return;
    }
    ESP_LOGW(TAG, "copying the bootloader to the recovery slot (0x%x)", CONFIG_BOOTLOADER_RECOVERY_OFFSET);
    if (!bootslot_copy(rec, prim, ESP_BOOTLOADER_SIZE, want)) {
        ESP_LOGE(TAG, "recovery bootloader copy failed; eFuse not burnt");
        return;
    }
    esp_err_t err = esp_efuse_set_recovery_bootloader_offset(CONFIG_BOOTLOADER_RECOVERY_OFFSET);
    ESP_LOGW(TAG, "recovery bootloader sector 0x%x burnt: %s", p->recovery_sector, esp_err_to_name(err));
}
#endif

#if HAVE_ARB && CONFIG_BOOTLOADER_ANTI_ROLLBACK_ENABLE
static void anti_rollback(const pc_harden_plan_t *p)
{
    esp_err_t err = ESP_OK;
    if (p->arb_enable) {
        err = esp_efuse_write_field_bit(ESP_EFUSE_BOOTLOADER_ANTI_ROLLBACK_EN);
        ESP_LOGW(TAG, "bootloader anti-rollback enabled: %s", esp_err_to_name(err));
    }
    if (err == ESP_OK && p->arb_version) {
        uint8_t bits = pc_arb_bits(p->arb_version);
        esp_efuse_batch_write_begin();
        err = raise(ESP_EFUSE_BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION_LO, bits & 0x7u);
        if (err == ESP_OK) {
            err = raise(ESP_EFUSE_BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION_HI, (bits >> 3) & 0x1u);
        }
        if (err == ESP_OK) {
            err = esp_efuse_batch_write_commit();
        } else {
            esp_efuse_batch_write_cancel();
        }
        ESP_LOGW(TAG, "bootloader anti-rollback version %u: %s", p->arb_version, esp_err_to_name(err));
    }
}
#endif

#if HAVE_C45
static void c45(const pc_harden_plan_t *p)
{
    esp_err_t err;
    if (p->no_fast_wake) {
        /* only the bit: its WR_DIS group 18 also holds SECURE_VERSION */
        err = esp_efuse_write_field_bit(ESP_EFUSE_SECURE_BOOT_DISABLE_FAST_WAKE);
        ESP_LOGW(TAG, "Secure Boot fast wake disabled: %s", esp_err_to_name(err));
    }
    if (p->usb_rom_print_off) {
        err = esp_efuse_write_field_bit(ESP_EFUSE_DIS_USB_SERIAL_JTAG_ROM_PRINT);
        ESP_LOGW(TAG, "USB ROM messages off: %s", esp_err_to_name(err));
    }
    if (p->uart_print_off) {
        err = esp_efuse_set_rom_log_scheme(ESP_EFUSE_ROM_LOG_ALWAYS_OFF);
        ESP_LOGW(TAG, "UART ROM messages off: %s", esp_err_to_name(err));
    }
    if (p->usb_jtag_off) {
        err = esp_efuse_write_field_bit(ESP_EFUSE_DIS_USB_JTAG);
        ESP_LOGW(TAG, "USB JTAG disabled: %s", esp_err_to_name(err));
    }
    if (p->pad_jtag_off) {
        err = esp_efuse_write_field_bit(ESP_EFUSE_DIS_PAD_JTAG);
        ESP_LOGW(TAG, "pad JTAG disabled: %s", esp_err_to_name(err));
    }
    if (p->secure_download) {
        /* last: from here on esptool can only write flash */
        err = esp_efuse_enable_rom_secure_download_mode();
        ESP_LOGW(TAG, "ROM download mode switched to secure download mode: %s", esp_err_to_name(err));
    }
}
#endif

void secfuse_apply(void)
{
    pc_harden_view_t v;
    secfuse_view(&v);
    if (!v.secure_boot_en) {
        ESP_LOGW(TAG, "no Secure Boot: hardening eFuses left alone");
        return;
    }
    pc_harden_policy_t pol = policy();
    pc_harden_plan_t p;
    pc_harden_decide(&v, &pol, &p);
#if HAVE_SCA
    if (p.sca_burn || p.sca_lock) {
        side_channel(&p);
    } else if (v.sca_locked && (v.dpa_level < pol.dpa_level || !v.xts_clk || !v.ecc_const_time)) {
        ESP_LOGW(TAG, "side-channel eFuses are write-protected below the policy (DPA %u, XTS clock %d, ECC %d)",
                 v.dpa_level, v.xts_clk, v.ecc_const_time);
    }
#endif
#if HAVE_RECOVERY && CONFIG_BOOTLOADER_RECOVERY_ENABLE
    if (p.recovery_setup) {
        recovery(&p);
    }
#endif
#if HAVE_ARB && CONFIG_BOOTLOADER_ANTI_ROLLBACK_ENABLE
    if (p.arb_enable || p.arb_version) {
        anti_rollback(&p);
    }
#endif
#if HAVE_C45
    c45(&p);
#endif
}

#else

void secfuse_apply(void)
{
}

#endif
