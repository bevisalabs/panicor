#include "secinfo.h"

#include <string.h>

#include "esp_app_desc.h"
#include "esp_bootloader_desc.h"
#include "esp_efuse.h"
#include "soc/efuse_reg.h"
#include "esp_efuse_table.h"
#include "esp_flash_encrypt.h"
#include "esp_secure_boot.h"
#include "keystore.h"
#include "pc_app.h"

bool secinfo_tamper_marker(void)
{
    uint8_t b[4] = {0};
    return esp_efuse_read_block(EFUSE_BLK3, b, 0, 8 * sizeof(b)) == ESP_OK && memcmp(b, "TMPR", 4) == 0;
}

uint16_t secinfo_flags(void)
{
    uint16_t f = 0;
    if (secinfo_tamper_marker()) {
        f |= PC_STATE_FLAG_TAMPER_MARKER;
    }
    if (esp_secure_boot_enabled()) {
        f |= PC_STATE_FLAG_SECURE_BOOT;
    }
    if (esp_efuse_is_flash_encryption_enabled() && esp_get_flash_encryption_mode() == ESP_FLASH_ENC_MODE_RELEASE) {
        f |= PC_STATE_FLAG_FLASH_ENCRYPTION;
    }
    if (esp_efuse_read_field_bit(ESP_EFUSE_DIS_PAD_JTAG) && esp_efuse_read_field_bit(ESP_EFUSE_DIS_USB_JTAG)) {
        f |= PC_STATE_FLAG_JTAG_DISABLED;
    }
    if (esp_efuse_read_field_bit(ESP_EFUSE_ENABLE_SECURITY_DOWNLOAD) || esp_efuse_read_field_bit(ESP_EFUSE_DIS_DOWNLOAD_MODE)) {
        f |= PC_STATE_FLAG_SECURE_DOWNLOAD;
    }
    if (ks_backend() == KS_BACKEND_EFUSE_ECDSA) {
        f |= PC_STATE_FLAG_EFUSE_IDENTITY;
    }
    return f;
}

static void put16(uint8_t *p, uint16_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

static void put32(uint8_t *p, uint32_t v)
{
    for (int i = 0; i < 4; i++) {
        p[i] = (uint8_t)(v >> (8 * i));
    }
}

static size_t count(const esp_efuse_desc_t *field[])
{
    size_t n = 0;
    esp_efuse_read_field_cnt(field, &n);
    return n;
}

void secinfo_report(uint8_t out[SECINFO_REPORT_LEN])
{
    memset(out, 0, SECINFO_REPORT_LEN);
    put16(out, secinfo_flags());
    static const esp_efuse_desc_t **bits[] = {
        ESP_EFUSE_SECURE_BOOT_EN,
        ESP_EFUSE_DIS_DIRECT_BOOT,
        ESP_EFUSE_DIS_DOWNLOAD_MODE,
        ESP_EFUSE_ENABLE_SECURITY_DOWNLOAD,
        ESP_EFUSE_DIS_DOWNLOAD_MANUAL_ENCRYPT,
        ESP_EFUSE_DIS_PAD_JTAG,
        ESP_EFUSE_DIS_USB_JTAG,
        NULL, /* 7: SOFT_DIS_JTAG odd (below) */
        ESP_EFUSE_SECURE_BOOT_KEY_REVOKE0,
        ESP_EFUSE_SECURE_BOOT_KEY_REVOKE1,
        ESP_EFUSE_SECURE_BOOT_KEY_REVOKE2,
        ESP_EFUSE_SECURE_BOOT_AGGRESSIVE_REVOKE,
        ESP_EFUSE_WR_DIS_SPI_BOOT_CRYPT_CNT,
        ESP_EFUSE_ECDSA_FORCE_USE_HARDWARE_K,
        ESP_EFUSE_DIS_USB_SERIAL_JTAG_ROM_PRINT,
    };
    uint16_t e = 0;
    for (size_t i = 0; i < sizeof(bits) / sizeof(bits[0]); i++) {
        if (bits[i] && esp_efuse_read_field_bit(bits[i])) {
            e |= (uint16_t)(1u << i);
        }
    }
    if (count(ESP_EFUSE_SOFT_DIS_JTAG) & 1) {
        e |= 1u << 7;
    }
    put16(out + 2, e);
    out[4] = (uint8_t)count(ESP_EFUSE_SPI_BOOT_CRYPT_CNT);
    out[5] = (uint8_t)count(ESP_EFUSE_SECURE_VERSION);
    for (int k = 0; k < 6; k++) {
        out[6 + k] = (uint8_t)esp_efuse_get_key_purpose((esp_efuse_block_t)(EFUSE_BLK_KEY0 + k));
    }
    uint8_t rd = 0;
    esp_efuse_read_field_blob(ESP_EFUSE_RD_DIS, &rd, 7);
    out[12] = rd;
    put16(out + 14, (uint16_t)esp_app_get_description()->secure_version);
    /* Reed-Solomon error counters of BLOCK1..BLOCK10 (4 bits per block: errors, fail). */
    put32(out + 16, REG_READ(EFUSE_RD_RS_ERR0_REG));
    put32(out + 20, REG_READ(EFUSE_RD_RS_ERR1_REG));
    const esp_bootloader_desc_t *bl = esp_bootloader_get_description();
    put32(out + 24, bl ? bl->version : 0);
}
