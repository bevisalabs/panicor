#include "pc_version.h"

uint32_t pc_fw_build(const char *version, size_t n)
{
    size_t i = 0;
    while (i < n && version[i] != '\0' && version[i] != '+') {
        i++;
    }
    if (i >= n || version[i] != '+') {
        return 0;
    }
    i++;
    uint64_t v = 0;
    size_t digits = 0;
    while (i < n && version[i] >= '0' && version[i] <= '9') {
        v = v * 10u + (uint64_t)(version[i] - '0');
        if (v > UINT32_MAX) {
            return 0;
        }
        i++;
        digits++;
    }
    return digits ? (uint32_t)v : 0;
}

bool pc_fw_update_allowed(uint32_t running, uint32_t next)
{
    return next >= running;
}
