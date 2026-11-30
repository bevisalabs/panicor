/* Sensor task: drives the BNO085 and feeds motion detection while a session is active.
 *
 * Between sessions the sensor sleeps (SHTP sleep command; the PCB has no NRST line).
 * sensor_start() resets it (soft reset), enables the reports at the configured rate and
 * starts detection; sensor_stop() puts it to sleep again. Each gyro report is one detection
 * sample. */
#pragma once

#include <stdbool.h>

#include "esp_err.h"
#include "pc_app.h"

/* Create the task (the sensor is not contacted yet: sensor_stop() puts it to sleep).
 * `on_latch` is called (from the sensor task) when detection latches MOTION or
 * SENSOR_FAULT. */
esp_err_t sensor_init(void (*on_latch)(void));

/* The sensor's user record (label) as read at the last sensor_start(); all zero: empty or not
 * readable. CONFIG `sensor_label` is written into an empty record first (write-once). */
void sensor_label(uint8_t out[PC_LABEL_LEN]);

/* The board has a switch-loop input (CONFIG input PC_INPUT_SWITCH). */
bool sensor_has_switch(void);

/* Start a detection run with `cfg` (already validated). Blocks until the sensor is
 * configured; ESP_OK when reports are enabled. */
esp_err_t sensor_start(const pc_config_t *cfg);

/* ESP_OK when the sensor acknowledged the sleep command (at boot: the sensor answers). */
esp_err_t sensor_stop(void);

/* The tamper mesh failed (tamper.c), now or at an earlier boot. Latches SENSOR_FAULT with
 * PC_REASON_TAMPER in a running session; every later sensor_start() returns
 * ESP_ERR_INVALID_STATE without starting the sensor. Safe to call from any task. */
void sensor_tamper(void);

/* Fill the detection fields of `t` and reset the per-frame aggregates. Also checks the
 * sensor timeout, so a stalled sensor task cannot hide a fault. */
void sensor_snapshot(pc_telemetry_t *t);
