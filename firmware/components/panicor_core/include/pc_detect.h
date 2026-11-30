/* Motion detection (docs/protocol.md, "Device rules"). Portable C, single-precision float. */
#pragma once

#include <stdint.h>

#include "pc_app.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Latest sensor values in SI units. The gyro report is the sample clock. */
typedef struct {
    float gyro[3];      /* rad/s, calibrated */
    float lin_accel[3]; /* m/s^2, gravity removed */
    float gravity[3];   /* m/s^2 */
    float mag[3];       /* uT, calibrated */
    float mag_raw[3];   /* uT, uncalibrated (constant hard-iron offset cancels in the delta) */
    float quat[4];      /* rotation vector i, j, k, real (magnetometer referenced) */
} pc_sample_t;

typedef struct {
    pc_config_t cfg;
    pc_state_t state;
    uint16_t reasons;
    /* baseline */
    uint32_t baseline_n;
    float grav_sum[3];
    float quat_sum[4];
    float mag_sum[3];
    float base_grav[3];
    float base_quat[4];
    float base_mag[3];
    /* debounce */
    uint32_t over_count;
    uint16_t over_bits;
    /* aggregates since last snapshot */
    uint16_t samples;
    uint32_t gyro_max;
    uint32_t accel_max;
    uint32_t tilt_max;
    uint32_t orient_max;
    uint32_t mag_max; /* 0.01 uT */
    pc_sample_t last;
} pc_detect_t;

void pc_detect_init(pc_detect_t *d, const pc_config_t *cfg);

/* Evaluate one sample. Returns the (possibly changed) state. MOTION and SENSOR_FAULT latch. */
pc_state_t pc_detect_sample(pc_detect_t *d, const pc_sample_t *s);

/* Latch SENSOR_FAULT with the given PC_REASON_* bit. */
void pc_detect_fault(pc_detect_t *d, uint16_t reason);

/* Latch MOTION with the given PC_REASON_* bit from an input outside the sensor (the switch
 * loop, C34); a latched SENSOR_FAULT stays. */
void pc_detect_motion(pc_detect_t *d, uint16_t reason);

/* Fill state, reasons and metrics of `t` (not seq/uptime) and reset the aggregates. */
void pc_detect_snapshot(pc_detect_t *d, pc_telemetry_t *t);

/* Helpers, exposed for tests. */
float pc_angle_between_vectors_deg(const float a[3], const float b[3]);
float pc_angle_between_quats_deg(const float a[4], const float b[4]);

#ifdef __cplusplus
}
#endif
