/* Security state reported in STATUS (pc_app.h PC_STATE_FLAG_*). */
#pragma once

#include <stdbool.h>
#include <stdint.h>

uint16_t secinfo_flags(void);

/* Security report for PROV INFO (docs/protocol.md "Security report", PLAN.md C30b): the
 * security eFuses as the chip has them, read with the eFuse API. Nothing secret. */
#define SECINFO_REPORT_LEN 32
void secinfo_report(uint8_t out[SECINFO_REPORT_LEN]);

/* The one-time eFuse tamper marker (BLOCK3, written by tamper.c). */
bool secinfo_tamper_marker(void);
