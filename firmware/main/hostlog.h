/* Logs to the host (PLAN.md C31): every log line (panicor's and ESP-IDF's) goes into a RAM
 * ring buffer through esp_log_set_vprintf; sessions hand them to the authenticated host as
 * LOG messages. Nothing is written to flash. With a console (development) the lines are
 * printed as well; release builds have no console (ESP_CONSOLE_NONE). */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "pc_app.h"

/* Once, first thing in app_main. Also records an abnormal reset reason of this boot. */
void hostlog_init(void);

/* The oldest entry not yet taken; false if there is none. */
bool hostlog_take(pc_log_t *out);
