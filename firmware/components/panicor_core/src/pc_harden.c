#include "pc_harden.h"

#include <string.h>

uint8_t pc_arb_bits(uint8_t version)
{
    if (version > PC_BL_SECURE_VERSION_MAX) {
        version = PC_BL_SECURE_VERSION_MAX;
    }
    return (uint8_t)((1u << version) - 1u);
}

uint8_t pc_arb_version(uint8_t bits)
{
    uint8_t v = 0;
    for (uint8_t i = 0; i < PC_BL_SECURE_VERSION_MAX; i++) {
        if (bits & (1u << i)) {
            v = (uint8_t)(i + 1u);
        }
    }
    return v;
}

static uint8_t at_most_3(uint8_t x)
{
    return x > 3 ? 3 : x;
}

void pc_harden_decide(const pc_harden_view_t *v, const pc_harden_policy_t *p, pc_harden_plan_t *out)
{
    memset(out, 0, sizeof(*out));
    if (!v->secure_boot_en) {
        return; /* development board without Secure Boot: never burn */
    }

    if (v->sca_supported && !v->sca_locked) {
        uint8_t dpa = at_most_3(p->dpa_level);
        uint8_t pseudo = v->flash_enc_on ? at_most_3(p->xts_pseudo_level) : 0;
        out->dpa_level = dpa > v->dpa_level ? dpa : 0;
        out->xts_pseudo_level = pseudo > v->xts_pseudo_level ? pseudo : 0;
        out->xts_clk = !v->xts_clk;
        out->ecc_const_time = !v->ecc_const_time;
        out->sca_burn = out->dpa_level || out->xts_pseudo_level || out->xts_clk || out->ecc_const_time;
        out->sca_lock = true; /* after the burns (or right away when all are already set) */
    }

    bool have_recovery = v->recovery_supported && v->recovery_sector != 0 &&
                         v->recovery_sector != PC_RECOVERY_SECTOR_DISABLED;
    if (v->recovery_supported && p->recovery_sector != 0 && p->recovery_sector != PC_RECOVERY_SECTOR_DISABLED &&
        v->recovery_sector == 0) {
        out->recovery_setup = true;
        out->recovery_sector = p->recovery_sector;
    }

    /* Anti-rollback only with a recovery bootloader in place (its sector burnt before), so a
     * failed bootloader update can never be the only copy. */
    if (v->arb_supported && p->anti_rollback && have_recovery && !out->recovery_setup) {
        out->arb_enable = !v->arb_en;
        uint8_t running = v->running_bl_version > PC_BL_SECURE_VERSION_MAX ? PC_BL_SECURE_VERSION_MAX
                                                                           : v->running_bl_version;
        out->arb_version = running > v->arb_efuse_version ? running : 0;
    }

    out->no_fast_wake = p->no_fast_wake && v->fast_wake_supported && !v->fast_wake_disabled;
    if (p->rom_print_off) {
        out->usb_rom_print_off = !v->usb_rom_print_off;
        out->uart_print_off = v->uart_print != 3;
    }
    out->secure_download = p->secure_download && !v->download_off && !v->secure_download;
    if (p->jtag_soft_off) {
        out->usb_jtag_off = !v->usb_jtag_off;
        bool soft_on = (v->soft_jtag_bits & 1u) == 0;
        if (!v->pad_jtag_off && soft_on && v->jtag_hmac_key && v->soft_jtag_bits < 3) {
            out->soft_jtag_add = (uint8_t)(3u - v->soft_jtag_bits);
        }
    }
}

bool pc_harden_plan_empty(const pc_harden_plan_t *p)
{
    return !p->sca_burn && !p->sca_lock && !p->recovery_setup && !p->arb_enable && !p->arb_version &&
           !p->no_fast_wake && !p->usb_rom_print_off && !p->uart_print_off && !p->secure_download &&
           !p->usb_jtag_off && !p->soft_jtag_add;
}

bool pc_harden_bootloader_ok(const pc_harden_view_t *v, uint8_t new_bl_version)
{
    if (!v->arb_supported || !v->arb_en) {
        return true;
    }
    return new_bl_version >= v->arb_efuse_version;
}
