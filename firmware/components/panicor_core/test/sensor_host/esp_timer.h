/* Host shim: microseconds since the test started (monotonic). */
#pragma once
#include <stdint.h>
int64_t esp_timer_get_time(void);
