/* Hardening eFuses the firmware burns itself (PLAN.md C41 c, docs/c5-release.md): the
 * side-channel settings, the recovery bootloader and bootloader anti-rollback on the C5.
 * Decisions: panicor_core pc_harden. Chip builds only. */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "esp_partition.h"
#include "pc_harden.h"

/* The chip's current values (all false/0 where the chip or build has none). */
void secfuse_view(pc_harden_view_t *v);
/* At start-up, before the first session: burns what the policy still needs, verifying each
 * step; never burns without Secure Boot. Logs what it did (to the host log as well). */
void secfuse_apply(void);
/* The recovery bootloader slot when the ROM uses it (its sector burnt), else NULL. */
const esp_partition_t *secfuse_recovery_active(void);
/* The ROM would start the primary bootloader: readable, and not below the bootloader
 * anti-rollback eFuse (a validly signed older bootloader is refused by the ROM, PLAN.md C44). */
bool secfuse_primary_bootable(void);
/* Self-heal (PLAN.md C44): when the primary bootloader is not bootable (broken or below the
 * anti-rollback eFuse) and the ROM runs the recovery bootloader, write the primary from the
 * recovery copy (read back). Returns true if it did. */
bool secfuse_heal_bootloader(void);
/* A bootloader with this anti-rollback version would still boot. */
bool secfuse_bootloader_allowed(uint8_t secure_version);
