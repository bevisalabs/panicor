#include "secinfo.h"

#include <string.h>

#include "esp_efuse.h"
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
    if (esp_flash_encryption_enabled() && esp_get_flash_encryption_mode() == ESP_FLASH_ENC_MODE_RELEASE) {
        f |= PC_STATE_FLAG_FLASH_ENCRYPTION;
    }
    if (esp_efuse_read_field_bit(ESP_EFUSE_DIS_PAD_JTAG) && esp_efuse_read_field_bit(ESP_EFUSE_DIS_USB_JTAG)) {
        f |= PC_STATE_FLAG_JTAG_DISABLED;
    }
    if (esp_efuse_read_field_bit(ESP_EFUSE_ENABLE_SECURITY_DOWNLOAD)) {
        f |= PC_STATE_FLAG_SECURE_DOWNLOAD;
    }
    if (ks_backend() == KS_BACKEND_EFUSE_ECDSA) {
        f |= PC_STATE_FLAG_EFUSE_IDENTITY;
    }
    return f;
}
