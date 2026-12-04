/* Hardening eFuses the firmware burns itself at the first secure boot (PLAN.md C41 c,
 * docs/c5-release.md): side-channel settings that no ESP-IDF code burns, the recovery
 * bootloader sector and bootloader anti-rollback. Portable C, host-tested; secfuse.c reads
 * the eFuses, carries out the plan and verifies each step.
 *
 * Rules (each only with Secure Boot on, so a development board without it never burns):
 * - side channel: raise SEC_DPA_LEVEL, XTS_DPA_PSEUDO_LEVEL (with flash encryption) to their
 *   targets, set XTS_DPA_CLK_ENABLE and ECC_FORCE_CONST_TIME, then write-protect their group
 *   (WR_DIS bit 14 on the C5). A group that is already write-protected is left alone.
 * - recovery bootloader: when the sector is unset (0), copy the running bootloader there and,
 *   after the read-back matched, burn the sector. A sector set to another value or disabled
 *   (0xFFF) is left alone.
 * - anti-rollback: only once a recovery bootloader exists; enable it and raise the eFuse
 *   version to the version of the bootloader that is running, never above it (the ROM would
 *   refuse to boot it).
 * - Secure Boot fast wake (PLAN.md C45): disable it, so a deep-sleep wake verifies the
 *   bootloader signature in full instead of comparing a digest kept in LP RAM, which code
 *   running on the chip could have set. Only the bit, never its write protection (WR_DIS
 *   group 18 also holds SECURE_VERSION).
 * - ROM messages off (release, C31): USB-Serial-JTAG ROM print off, UART ROM print "always
 *   off".
 * - Secure download mode (locked development profile): when ROM download mode is still fully
 *   open, switch it to the secure mode (flash writes only: no reading flash, RAM, registers or
 *   eFuses, no stub, no encrypted writes).
 * - JTAG (locked development profile): USB JTAG off for good; pad JTAG soft-disabled only
 *   when an HMAC_DOWN_JTAG key is in eFuse (it re-enables JTAG with a token from that key);
 *   without the key soft-disabling would be permanent, so it is left to the release flow.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define PC_RECOVERY_SECTOR_DISABLED 0xFFFu
#define PC_BL_SECURE_VERSION_MAX 4u /* 4 thermometer bits */

typedef struct {
    bool secure_boot_en;
    bool flash_enc_on;
    /* side channel */
    bool sca_supported;
    bool sca_locked;          /* their write-protection bit is set */
    uint8_t dpa_level;        /* SEC_DPA_LEVEL 0..3 */
    uint8_t xts_pseudo_level; /* XTS_DPA_PSEUDO_LEVEL 0..3 */
    bool xts_clk;             /* XTS_DPA_CLK_ENABLE */
    bool ecc_const_time;      /* ECC_FORCE_CONST_TIME */
    /* recovery bootloader */
    bool recovery_supported;
    uint16_t recovery_sector; /* 0 unset, 0xFFF disabled */
    /* bootloader anti-rollback */
    bool arb_supported;
    bool arb_en;
    uint8_t arb_efuse_version;   /* 0..4 */
    uint8_t running_bl_version;  /* secure_version of the running bootloader, 0..4 */
    /* C45 */
    bool fast_wake_supported;
    bool fast_wake_disabled;  /* SECURE_BOOT_DISABLE_FAST_WAKE */
    bool usb_rom_print_off;   /* DIS_USB_SERIAL_JTAG_ROM_PRINT */
    uint8_t uart_print;       /* UART_PRINT_CONTROL 0..3, 3 = always off */
    bool download_off;        /* DIS_DOWNLOAD_MODE */
    bool secure_download;     /* ENABLE_SECURITY_DOWNLOAD */
    bool usb_jtag_off;        /* DIS_USB_JTAG */
    bool pad_jtag_off;        /* DIS_PAD_JTAG (hard) */
    uint8_t soft_jtag_bits;   /* number of SOFT_DIS_JTAG bits set, 0..3; odd = disabled */
    bool jtag_hmac_key;       /* a key block with purpose HMAC_DOWN_JTAG exists */
} pc_harden_view_t;

typedef struct {
    uint8_t dpa_level;        /* targets, 0..3 */
    uint8_t xts_pseudo_level;
    uint16_t recovery_sector; /* 0: no recovery bootloader */
    bool anti_rollback;
    bool no_fast_wake;
    bool rom_print_off;
    bool secure_download;
    bool jtag_soft_off;
} pc_harden_policy_t;

typedef struct {
    /* side channel: values to reach (bits already set stay set) */
    bool sca_burn;
    uint8_t dpa_level, xts_pseudo_level;
    bool xts_clk, ecc_const_time;
    bool sca_lock;
    /* recovery: copy, read back, then burn the sector */
    bool recovery_setup;
    uint16_t recovery_sector;
    /* anti-rollback */
    bool arb_enable;
    uint8_t arb_version; /* raise to this (0: leave) */
    /* C45 */
    bool no_fast_wake;
    bool usb_rom_print_off;
    bool uart_print_off;
    bool secure_download;
    bool usb_jtag_off;
    uint8_t soft_jtag_add; /* SOFT_DIS_JTAG bits to add (to reach 3) */
} pc_harden_plan_t;

void pc_harden_decide(const pc_harden_view_t *v, const pc_harden_policy_t *p, pc_harden_plan_t *out);
/* Nothing to burn. */
bool pc_harden_plan_empty(const pc_harden_plan_t *p);

/* A bootloader update the ROM would still boot: version at least the eFuse version. */
bool pc_harden_bootloader_ok(const pc_harden_view_t *v, uint8_t new_bl_version);

/* Thermometer code of the bootloader anti-rollback version (0x0, 0x1, 0x3, 0x7, 0xF). */
uint8_t pc_arb_bits(uint8_t version);
/* Version from the bits; an invalid pattern counts as its highest set bit (fail closed). */
uint8_t pc_arb_version(uint8_t bits);
