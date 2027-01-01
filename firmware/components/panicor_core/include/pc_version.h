/* Firmware build order (PLAN.md C44): the image's version string (esp_app_desc_t.version) is
 * "<major>.<minor>.<patch>+<build>.g<commit>[-dirty]" with a build number that only grows
 * (firmware/CMakeLists.txt: commits on the branch). An update to an image with a smaller build
 * number is a downgrade and refused, by the device and by the host. Images without "+<build>"
 * (before C44) count as build 0. Portable C, host-tested. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* The build number in a version string of at most `n` bytes (need not be terminated); 0 when
 * there is none or it does not fit 32 bits. */
uint32_t pc_fw_build(const char *version, size_t n);

/* An image with build `next` may replace one with build `running`: not older. */
bool pc_fw_update_allowed(uint32_t running, uint32_t next);
