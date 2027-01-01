/* TEE image update through the update mode (PLAN.md C46 step 4, docs/protocol.md
 * "UPDATE_BEGIN_TEE"). update_ota.c forwards begin/write/finish/abort/reboot here while a TEE
 * update runs. Without ESP-TEE every call refuses (PC_UPDATE_NO_SLOT). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "pc_app.h"

/* Checks size and secure version (never below the running TEE's), erases the passive TEE
 * slot (ESP-TEE: esp_tee_ota_begin). */
uint8_t update_tee_begin(const pc_update_begin_t *b);
uint8_t update_tee_write(uint32_t offset, const uint8_t *data, size_t len);
/* SHA-256 and the image's own secure version (its app descriptor) against UPDATE_BEGIN_TEE.
 * The signature is checked by update_tee_reboot() (ESP-TEE verifies before switching). */
uint8_t update_tee_finish(void);
void update_tee_abort(void);
uint32_t update_tee_written(void);
/* Switch to the new TEE and restart (esp_tee_ota_end verifies the image; on failure the old
 * TEE stays and the device restarts normally). Does not return. */
void update_tee_reboot(void);
