/* secinfo.h for the Linux build: no eFuses.
 *   PANICOR_SIM_TAMPER_MARKER (a file path): while the file exists, the eFuse tamper marker
 *                              counts as set.
 *   PANICOR_SIM_RELEASE        set: the chip reports the release state (Secure Boot, flash
 *                              encryption release, JTAG and download mode off, eFuse key). */
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "pc_app.h"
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
    uint16_t f = secinfo_tamper_marker() ? PC_STATE_FLAG_TAMPER_MARKER : 0;
    if (release()) {
        f |= PC_STATE_FLAG_SECURE_BOOT | PC_STATE_FLAG_FLASH_ENCRYPTION | PC_STATE_FLAG_JTAG_DISABLED |
             PC_STATE_FLAG_SECURE_DOWNLOAD | PC_STATE_FLAG_EFUSE_IDENTITY;
    }
    return f;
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
        static const uint8_t purposes[6] = {9, 10, 4, 1, 0, 0}; /* DIGEST0, DIGEST1, XTS, ECDSA */
        memcpy(out + 6, purposes, 6);
        out[12] = 0x0C;                              /* RD_DIS: KEY2 (XTS) and KEY3 (ECDSA) */
    }
}
