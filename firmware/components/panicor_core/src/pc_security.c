#include "pc_security.h"

#include "pc_app.h"

uint16_t pc_security_flags(const pc_efuse_view_t *e)
{
    uint16_t f = 0;
    if (e->tamper_marker) {
        f |= PC_STATE_FLAG_TAMPER_MARKER;
    }
    if (e->secure_boot_en) {
        f |= PC_STATE_FLAG_SECURE_BOOT;
    }
    /* Release: every counter bit set (encryption on for good), the counter write-protected
     * and no manual encryption from the ROM. ESP-IDF's own release test also accepts an odd,
     * write-protected counter; the host's enrolment check and this flag ask for the full one. */
    if (e->crypt_cnt_width > 0 && e->crypt_cnt_set == e->crypt_cnt_width && e->wr_dis_crypt_cnt &&
        e->dis_download_manual_encrypt) {
        f |= PC_STATE_FLAG_FLASH_ENCRYPTION;
    }
    /* Both JTAG paths burnt off, and the soft disable set as well (an HMAC re-enable of the
     * soft disable has nothing to unlock then). */
    if (e->dis_pad_jtag && e->dis_usb_jtag && (e->soft_dis_jtag_set & 1)) {
        f |= PC_STATE_FLAG_JTAG_DISABLED;
    }
    if (e->dis_download_mode || e->enable_security_download) {
        f |= PC_STATE_FLAG_SECURE_DOWNLOAD;
    }
    if (e->efuse_identity) {
        f |= PC_STATE_FLAG_EFUSE_IDENTITY;
    }
    return f;
}
