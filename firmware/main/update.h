/* Firmware update into the inactive slot (docs/protocol.md "Firmware update", PLAN.md C29).
 *
 * The session calls begin/write/finish for an update session; app_main calls boot_check at
 * start-up and the session calls session_ok after an accepted STATUS. One update at a time,
 * from the link task only. Implementations: update_ota.c (chip), test/linux-device stub. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "pc_app.h"

/* PC_UPDATE_* status. Checks size, slot and security version; prepares the slot. */
uint8_t update_begin(const pc_update_begin_t *b);
/* The same for a bootloader (b->secure_version = the bootloader version, never below the
 * running one): staged in the passive app slot, verified as a bootloader (with Secure Boot:
 * its signature), then update_finish() copies it over the bootloader: first into the recovery
 * slot when the ROM uses one (its sector burnt), then over the primary one. */
uint8_t update_begin_bootloader(const pc_update_begin_t *b);
/* The same for a TEE image (PLAN.md C46, update_tee.c): never below the running TEE's
 * secure version; update_reboot() then lets ESP-TEE verify and switch to it. */
uint8_t update_begin_tee(const pc_update_begin_t *b);
/* Next chunk; must continue exactly at the bytes written so far. */
uint8_t update_write(uint32_t offset, const uint8_t *data, size_t len);
/* All bytes there: SHA-256, image check (with Secure Boot: signature), boot slot set. */
uint8_t update_finish(void);
/* Drop an unfinished update (session ended early). */
void update_abort(void);
uint32_t update_written(void);
/* Reboot into the new image (after the session has said goodbye). Does not return. */
void update_reboot(void);

/* Start-up: a freshly updated image is "pending verify". `self_check_ok`: the identity key
 * is usable (committed: its public key known) and the sensor answered. A failed self-check
 * rolls back at once; otherwise the image has UPDATE_VERIFY_MS for its first accepted
 * session, then it rolls back. */
#define UPDATE_VERIFY_MS 60000
void update_boot_check(bool self_check_ok);
/* An accepted session: a pending image is good (with anti-rollback this burns the image's
 * secure version into the eFuse, irreversibly). */
void update_session_ok(void);
/* The running image came from an update and waits for its confirming session. */
bool update_pending(void);
/* The image part of UPDATE_STATE: versions, project, pending, self-check. */
void update_fill_state(pc_update_state_t *s);
/* The version of the bootloader in flash (esp_bootloader_desc_t at offset 0); 0 if unreadable. */
uint32_t update_bootloader_version(void);
