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
} pc_harden_view_t;

typedef struct {
    uint8_t dpa_level;        /* targets, 0..3 */
    uint8_t xts_pseudo_level;
    uint16_t recovery_sector; /* 0: no recovery bootloader */
    bool anti_rollback;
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
} pc_harden_plan_t;

void pc_harden_decide(const pc_harden_view_t *v, const pc_harden_policy_t *p, pc_harden_plan_t *out);

/* A bootloader update the ROM would still boot: version at least the eFuse version. */
bool pc_harden_bootloader_ok(const pc_harden_view_t *v, uint8_t new_bl_version);

/* Thermometer code of the bootloader anti-rollback version (0x0, 0x1, 0x3, 0x7, 0xF). */
uint8_t pc_arb_bits(uint8_t version);
/* Version from the bits; an invalid pattern counts as its highest set bit (fail closed). */
uint8_t pc_arb_version(uint8_t bits);
