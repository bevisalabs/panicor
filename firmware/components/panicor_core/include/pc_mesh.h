/* Tamper mesh check (PLAN.md C11). Portable C; the GPIO access is passed in.
 *
 * The mesh is one long line on an inner PCB layer; OUT drives one end, IN reads the other.
 * For every bit of a random pattern the IN pull is set to the opposite level before OUT is
 * driven, so
 *   - an open line reads the pull (the opposite level),
 *   - a line shorted to GND or 3V3 reads a constant,
 *   - a line fed from elsewhere (replayed or emulated) does not know the random bits.
 * Each pattern also contains a fixed 1 and 0, so a constant level never passes. */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    void *ctx;
    void (*drive)(void *ctx, int level); /* OUT to 0/1 */
    void (*pull)(void *ctx, int level);  /* IN weak pull towards 0/1 */
    int (*read)(void *ctx);              /* IN level, 0/1 */
    void (*settle)(void *ctx);           /* wait for the line to settle (a few us) */
} pc_mesh_io_t;

/* One pass over the 32 bits of `pattern` plus a fixed 1 and 0. Leaves OUT low and the IN
 * pull low. Returns true if every bit was read back. */
bool pc_mesh_check(const pc_mesh_io_t *io, uint32_t pattern);

/* Check with `pattern1`; on a mismatch check again with `pattern2` (a single glitch, e.g.
 * ESD, is not a tamper event). Returns true if the mesh is intact. */
bool pc_mesh_verify(const pc_mesh_io_t *io, uint32_t pattern1, uint32_t pattern2);

#ifdef __cplusplus
}
#endif
