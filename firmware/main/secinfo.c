#include "secinfo.h"

#include <string.h>

#include "esp_app_desc.h"
#include "update.h"
#include "esp_efuse.h"
#include "soc/efuse_reg.h"
#include "soc/soc_caps.h"
#include "esp_efuse_table.h"
#include "keystore.h"
#include "pc_app.h"
#include "pc_security.h"

/* ESP32-C5: the Reed-Solomon error registers carry DATA in their names (same nibble layout as
 * the H2), and there is no ECDSA_FORCE_USE_HARDWARE_K field (report bit 13 stays 0). */
#ifndef EFUSE_RD_RS_ERR0_REG
#define EFUSE_RD_RS_ERR0_REG EFUSE_RD_RS_DATA_ERR0_REG
#define EFUSE_RD_RS_ERR1_REG EFUSE_RD_RS_DATA_ERR1_REG
#endif

bool secinfo_tamper_marker(void)
{
    uint8_t b[4] = {0};
    return esp_efuse_read_block(EFUSE_BLK3, b, 0, 8 * sizeof(b)) == ESP_OK && memcmp(b, "TMPR", 4) == 0;
}

static size_t count(const esp_efuse_desc_t *field[])
{
    size_t n = 0;
    esp_efuse_read_field_cnt(field, &n);
    return n;
}

uint16_t secinfo_flags(void)
{
    const pc_efuse_view_t e = {
        .tamper_marker = secinfo_tamper_marker(),
        .secure_boot_en = esp_efuse_read_field_bit(ESP_EFUSE_SECURE_BOOT_EN),
        .crypt_cnt_set = (uint8_t)count(ESP_EFUSE_SPI_BOOT_CRYPT_CNT),
        .crypt_cnt_width = (uint8_t)ESP_EFUSE_SPI_BOOT_CRYPT_CNT[0]->bit_count,
        .wr_dis_crypt_cnt = esp_efuse_read_field_bit(ESP_EFUSE_WR_DIS_SPI_BOOT_CRYPT_CNT),
        .dis_download_manual_encrypt = esp_efuse_read_field_bit(ESP_EFUSE_DIS_DOWNLOAD_MANUAL_ENCRYPT),
        .dis_pad_jtag = esp_efuse_read_field_bit(ESP_EFUSE_DIS_PAD_JTAG),
        .dis_usb_jtag = esp_efuse_read_field_bit(ESP_EFUSE_DIS_USB_JTAG),
        .soft_dis_jtag_set = (uint8_t)count(ESP_EFUSE_SOFT_DIS_JTAG),
        .dis_download_mode = esp_efuse_read_field_bit(ESP_EFUSE_DIS_DOWNLOAD_MODE),
        .enable_security_download = esp_efuse_read_field_bit(ESP_EFUSE_ENABLE_SECURITY_DOWNLOAD),
        .efuse_identity = ks_backend() == KS_BACKEND_EFUSE_ECDSA,
    };
    return pc_security_flags(&e);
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
#if SOC_EFUSE_ECDSA_USE_HARDWARE_K
        ESP_EFUSE_ECDSA_FORCE_USE_HARDWARE_K,
#else
        NULL, /* 13: no such eFuse */
#endif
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
    put32(out + 24, update_bootloader_version());
}
