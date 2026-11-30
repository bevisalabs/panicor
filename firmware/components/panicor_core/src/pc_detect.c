#include "pc_detect.h"

#include <math.h>
#include <string.h>

#define RAD2DEG 57.29577951f

static float norm3(const float v[3])
{
    return sqrtf(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
}

static float clampf(float v, float lo, float hi)
{
    return v < lo ? lo : (v > hi ? hi : v);
}

static uint32_t to_milli(float v)
{
    if (!(v > 0.0f)) { /* also catches NaN */
        return 0;
    }
    float m = v * 1000.0f;
    return m >= 4.0e9f ? 4000000000u : (uint32_t)m;
}

float pc_angle_between_vectors_deg(const float a[3], const float b[3])
{
    float na = norm3(a), nb = norm3(b);
    if (na < 1e-6f || nb < 1e-6f) {
        return 180.0f; /* undefined direction: treat as maximal change */
    }
    float c = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (na * nb);
    return acosf(clampf(c, -1.0f, 1.0f)) * RAD2DEG;
}

float pc_angle_between_quats_deg(const float a[4], const float b[4])
{
    float na = sqrtf(a[0] * a[0] + a[1] * a[1] + a[2] * a[2] + a[3] * a[3]);
    float nb = sqrtf(b[0] * b[0] + b[1] * b[1] + b[2] * b[2] + b[3] * b[3]);
    if (na < 1e-6f || nb < 1e-6f) {
        return 180.0f;
    }
    float dot = fabsf(a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]) / (na * nb);
    return 2.0f * acosf(clampf(dot, 0.0f, 1.0f)) * RAD2DEG;
}

void pc_detect_init(pc_detect_t *d, const pc_config_t *cfg)
{
    memset(d, 0, sizeof(*d));
    d->cfg = *cfg;
    d->state = PC_STATE_BASELINE;
}

static int latched(const pc_detect_t *d)
{
    return d->state == PC_STATE_MOTION || d->state == PC_STATE_SENSOR_FAULT;
}

void pc_detect_fault(pc_detect_t *d, uint16_t reason)
{
    d->reasons |= reason;
    if (d->state != PC_STATE_MOTION) {
        d->state = PC_STATE_SENSOR_FAULT;
    }
}

void pc_detect_motion(pc_detect_t *d, uint16_t reason)
{
    d->reasons |= reason;
    if (d->state != PC_STATE_SENSOR_FAULT) {
        d->state = PC_STATE_MOTION;
    }
}

static void finish_baseline(pc_detect_t *d)
{
    float n = (float)d->baseline_n;
    for (int i = 0; i < 3; i++) {
        d->base_grav[i] = d->grav_sum[i] / n;
        d->base_mag[i] = d->mag_sum[i] / n;
    }
    float qn = sqrtf(d->quat_sum[0] * d->quat_sum[0] + d->quat_sum[1] * d->quat_sum[1] +
                     d->quat_sum[2] * d->quat_sum[2] + d->quat_sum[3] * d->quat_sum[3]);
    for (int i = 0; i < 4; i++) {
        d->base_quat[i] = qn > 1e-6f ? d->quat_sum[i] / qn : (i == 3 ? 1.0f : 0.0f);
    }
    d->state = PC_STATE_QUIET;
}

pc_state_t pc_detect_sample(pc_detect_t *d, const pc_sample_t *s)
{
    d->last = *s;
    if (d->samples < UINT16_MAX) {
        d->samples++;
    }

    float gyro = norm3(s->gyro);
    float accel = norm3(s->lin_accel);
    uint32_t gyro_m = to_milli(gyro);
    uint32_t accel_m = to_milli(accel);
    uint32_t tilt_m = 0, orient_m = 0, mag_c = 0;

    if (d->state == PC_STATE_BASELINE) {
        /* Sign-align quaternions (q and -q are the same rotation) before averaging. */
        float sign = 1.0f;
        if (d->baseline_n > 0) {
            float dot = 0.0f;
            for (int i = 0; i < 4; i++) {
                dot += d->quat_sum[i] * s->quat[i];
            }
            sign = dot < 0.0f ? -1.0f : 1.0f;
        }
        for (int i = 0; i < 3; i++) {
            d->grav_sum[i] += s->gravity[i];
            d->mag_sum[i] += s->mag_raw[i];
        }
        for (int i = 0; i < 4; i++) {
            d->quat_sum[i] += sign * s->quat[i];
        }
        d->baseline_n++;
    } else {
        tilt_m = to_milli(pc_angle_between_vectors_deg(s->gravity, d->base_grav));
        orient_m = to_milli(pc_angle_between_quats_deg(s->quat, d->base_quat));
        float dm[3] = {s->mag_raw[0] - d->base_mag[0], s->mag_raw[1] - d->base_mag[1], s->mag_raw[2] - d->base_mag[2]};
        mag_c = to_milli(norm3(dm) / 10.0f); /* uT -> 0.01 uT */
    }

    if (gyro_m > d->gyro_max) d->gyro_max = gyro_m;
    if (accel_m > d->accel_max) d->accel_max = accel_m;
    if (tilt_m > d->tilt_max) d->tilt_max = tilt_m;
    if (orient_m > d->orient_max) d->orient_max = orient_m;
    if (mag_c > d->mag_max) d->mag_max = mag_c;

    if (latched(d)) {
        return d->state;
    }

    uint16_t over = 0;
    const pc_config_t *c = &d->cfg;
    if (c->gyro_mrad_s && gyro_m > c->gyro_mrad_s) over |= PC_REASON_GYRO;
    if (c->accel_mm_s2 && accel_m > c->accel_mm_s2) over |= PC_REASON_ACCEL;
    if (d->state != PC_STATE_BASELINE) {
        if (c->tilt_mdeg && tilt_m > c->tilt_mdeg) over |= PC_REASON_TILT;
        if (c->orientation_mdeg && orient_m > c->orientation_mdeg) over |= PC_REASON_ORIENTATION;
        if (c->mag_delta_cut && mag_c > c->mag_delta_cut) over |= PC_REASON_MAGNETIC;
    }

    if (over) {
        d->over_count++;
        d->over_bits |= over;
        if (d->over_count >= c->debounce_samples) {
            d->reasons |= d->over_bits;
            d->state = PC_STATE_MOTION;
            return d->state;
        }
    } else {
        d->over_count = 0;
        d->over_bits = 0;
    }

    if (d->state == PC_STATE_BASELINE && d->baseline_n >= c->baseline_samples) {
        finish_baseline(d);
    }
    return d->state;
}

static int32_t to_milli_signed(float v)
{
    float m = v * 1000.0f;
    if (m != m) return 0;
    if (m > 2.0e9f) return 2000000000;
    if (m < -2.0e9f) return -2000000000;
    return (int32_t)m;
}

static int16_t to_q14(float v)
{
    float q = clampf(v, -1.99f, 1.99f) * 16384.0f;
    return (int16_t)lrintf(q);
}

void pc_detect_snapshot(pc_detect_t *d, pc_telemetry_t *t)
{
    t->state = (uint8_t)d->state;
    t->reasons = d->reasons;
    t->samples = d->samples;
    t->gyro_max_mrad_s = d->gyro_max;
    t->accel_max_mm_s2 = d->accel_max;
    t->tilt_max_mdeg = d->tilt_max;
    t->orientation_max_mdeg = d->orient_max;
    t->mag_delta_max_cut = d->mag_max;
    for (int i = 0; i < 3; i++) {
        t->gyro_mrad_s[i] = to_milli_signed(d->last.gyro[i]);
        t->accel_mm_s2[i] = to_milli_signed(d->last.lin_accel[i]);
        t->mag_cut[i] = to_milli_signed(d->last.mag[i] / 10.0f); /* uT -> 0.01 uT */
    }
    for (int i = 0; i < 4; i++) {
        t->rotation_q14[i] = to_q14(d->last.quat[i]);
    }
    d->samples = 0;
    d->gyro_max = d->accel_max = d->tilt_max = d->orient_max = d->mag_max = 0;
}
