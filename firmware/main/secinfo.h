/* Security state reported in STATUS (pc_app.h PC_STATE_FLAG_*). */
#pragma once

#include <stdbool.h>
#include <stdint.h>

uint16_t secinfo_flags(void);

/* The one-time eFuse tamper marker (BLOCK3, written by tamper.c). */
bool secinfo_tamper_marker(void);
