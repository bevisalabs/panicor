/* Tamper mesh supervision (PLAN.md C11, hardware/gen/gen_pcb.py add_mesh).
 *
 * The PCB carries one long line on an inner layer under the module and the BNO085, from
 * BOARD_MESH_OUT to BOARD_MESH_IN. tamper_init() reads the stored flag, checks the line once
 * and then every CONFIG_PANICOR_TAMPER_MESH_PERIOD_MS (pc_mesh.c: random pattern, open and
 * short detection). On a failure the flag is stored in NVS for good and sensor_tamper()
 * latches the fault. Without a mesh in board.h, or with the option off, it does nothing. */
#pragma once

#include <stdbool.h>

/* Call once after store_init() and sensor_init(), before the link starts. */
void tamper_init(void);

/* True once a failure was seen (at this or an earlier boot). */
bool tamper_detected(void);
