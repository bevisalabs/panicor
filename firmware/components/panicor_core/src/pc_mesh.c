#include "pc_mesh.h"

static bool bit_ok(const pc_mesh_io_t *io, int level)
{
    io->pull(io->ctx, !level);
    io->drive(io->ctx, level);
    io->settle(io->ctx);
    return io->read(io->ctx) == level;
}

bool pc_mesh_check(const pc_mesh_io_t *io, uint32_t pattern)
{
    bool ok = true;
    /* All bits are always clocked out, so the time taken does not depend on the result. */
    for (int i = 0; i < 32; i++) {
        ok &= bit_ok(io, (int)((pattern >> i) & 1u));
    }
    ok &= bit_ok(io, 1);
    ok &= bit_ok(io, 0);
    io->drive(io->ctx, 0);
    io->pull(io->ctx, 0);
    return ok;
}

bool pc_mesh_verify(const pc_mesh_io_t *io, uint32_t pattern1, uint32_t pattern2)
{
    return pc_mesh_check(io, pattern1) || pc_mesh_check(io, pattern2);
}
