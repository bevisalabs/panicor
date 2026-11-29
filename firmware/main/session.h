/* One TLS 1.3 session (docs/protocol.md section 2). Runs in the link task after a
 * HELLO(session) was acknowledged. Returns when the session ends for any reason. */
#pragma once

#include <stdbool.h>

#include "pc_link.h"

/* Returns true if the session ended because a new HELLO arrived; that frame is then
 * available through session_pending_hello(). */
bool session_run(void);
/* An update-mode session (HELLO mode 3, frozen since 1.0): same TLS, then only the update
 * messages; not counted as a session. Returns like session_run. */
bool session_run_update(void);

const pc_frame_t *session_pending_hello(void);

/* Called from the sensor task on a MOTION / SENSOR_FAULT latch. */
void session_notify_latch(void);
