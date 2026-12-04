/* The bootloader regions in flash as partitions (PLAN.md C30c, C41 c): the primary bootloader
 * (H2 0x0, C5 0x2000, up to the partition table) and, where the ROM supports it, the recovery
 * bootloader (CONFIG_BOOTLOADER_RECOVERY_OFFSET, same size). Both are bootloader-type regions:
 * with flash encryption every read and write goes through it. Chip builds only. */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "esp_partition.h"

const esp_partition_t *bootslot_primary(void);
/* NULL when this build has no recovery bootloader. */
const esp_partition_t *bootslot_recovery(void);
/* SHA-256 over the first `len` bytes (decrypted reads with flash encryption). */
bool bootslot_hash(const esp_partition_t *p, uint32_t len, uint8_t out[32]);
/* Copy `len` bytes (rounded up to whole sectors) from `src` to `dst` and read `dst` back:
 * its first `len` bytes must hash to `want`. Two attempts. */
bool bootslot_copy(const esp_partition_t *dst, const esp_partition_t *src, uint32_t len, const uint8_t want[32]);
