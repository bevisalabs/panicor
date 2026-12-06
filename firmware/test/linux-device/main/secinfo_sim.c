/* secinfo.h for the Linux build: no eFuses.
 *   PANICOR_SIM_TAMPER_MARKER (a file path): while the file exists, the eFuse tamper marker
 *                              counts as set.
 *   PANICOR_SIM_RELEASE        set: the chip reports the release state (Secure Boot, flash
 *                              encryption release, JTAG and download mode off, eFuse key). */
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "pc_app.h"
#include "pc_security.h"
#include "secinfo.h"

bool secinfo_tamper_marker(void)
{
    const char *p = getenv("PANICOR_SIM_TAMPER_MARKER");
    return p && access(p, F_OK) == 0;
}

static bool release(void)
{
    return getenv("PANICOR_SIM_RELEASE") != NULL;
}

uint16_t secinfo_flags(void)
{
    /* The same derivation as on the chip: release = the locked-down devkit's eFuses. */
    bool r = release();
    const pc_efuse_view_t e = {
        .tamper_marker = secinfo_tamper_marker(),
        .secure_boot_en = r,
        .crypt_cnt_set = r ? 3 : 0,
        .crypt_cnt_width = 3,
        .wr_dis_crypt_cnt = r,
        .dis_download_manual_encrypt = r,
        .dis_pad_jtag = r,
        .dis_usb_jtag = r,
        .soft_dis_jtag_set = r ? 3 : 0,
        .dis_download_mode = r,
        .efuse_identity = r,
    };
    return pc_security_flags(&e);
}

void secinfo_report(uint8_t out[SECINFO_REPORT_LEN])
{
    memset(out, 0, SECINFO_REPORT_LEN);
    uint16_t f = secinfo_flags();
    out[0] = (uint8_t)f;
    out[1] = (uint8_t)(f >> 8);
    if (release()) {
        /* SECURE_BOOT_EN, DIS_DIRECT_BOOT, DIS_DOWNLOAD_MODE, DIS_DOWNLOAD_MANUAL_ENCRYPT,
         * DIS_PAD_JTAG, DIS_USB_JTAG, SOFT_DIS_JTAG, REVOKE2, WR_DIS_CRYPT_CNT */
        uint16_t e = 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020 | 0x0040 | 0x0080 | 0x0400 | 0x1000;
        out[2] = (uint8_t)e;
        out[3] = (uint8_t)(e >> 8);
        out[4] = 3;                                  /* SPI_BOOT_CRYPT_CNT 0b111 */
        /* the release layout (PLAN.md C46 step 5): device key, TEE storage key from the key
         * stage, then the digests and the flash encryption key of the first boot */
        static const uint8_t purposes[6] = {1, 8, 9, 10, 4, 0}; /* ECDSA, HMAC_UP, DIGEST0/1, XTS */
        memcpy(out + 6, purposes, 6);
        out[12] = 0x13;                              /* RD_DIS: KEY0, KEY1, KEY4 */
    }
}
