/* sensor.h for the Linux build: a still sensor at the configured rate, driven through the
 * real detection code (pc_detect.c).
 *
 * Environment: PANICOR_SIM_MOTION - while a file exists at this path, the gyro reads
 * 2 rad/s. PANICOR_SIM_STALL - while it exists, no samples are produced (sensor timeout).
 * Tamper: see tamper_sim.c. */
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "esp_check.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "pc_detect.h"
#include "sensor.h"

static const char *TAG = "sensor-sim";

static void (*s_on_latch)(void);
static SemaphoreHandle_t s_lock;
static atomic_bool s_running;
static pc_config_t s_cfg;
static pc_detect_t s_det;
static int64_t s_last_sample_us;
static atomic_bool s_tampered;

static bool exists(const char *env)
{
    const char *p = getenv(env);
    return p && access(p, F_OK) == 0;
}

static bool latched(pc_state_t s)
{
    return s == PC_STATE_MOTION || s == PC_STATE_SENSOR_FAULT;
}

static void sim_task(void *arg)
{
    (void)arg;
    TickType_t last = xTaskGetTickCount();
    for (;;) {
        if (!atomic_load(&s_running)) {
            vTaskDelay(5);
            last = xTaskGetTickCount();
            continue;
        }
        TickType_t period = pdMS_TO_TICKS(1000 / s_cfg.sensor_rate_hz);
        vTaskDelayUntil(&last, period ? period : 1);
        if (exists("PANICOR_SIM_STALL")) {
            continue;
        }
        pc_sample_t s;
        memset(&s, 0, sizeof(s));
        s.gravity[2] = 9.81f;
        s.quat[3] = 1.0f;
        s.mag[0] = 25.0f;
        s.mag_raw[0] = 25.0f;
        s.mag_raw[2] = 40.0f;
        if (exists("PANICOR_SIM_MOTION")) {
            s.gyro[2] = 2.0f;
        }
        xSemaphoreTake(s_lock, portMAX_DELAY);
        bool notify = false;
        if (atomic_load(&s_running)) {
            pc_state_t before = s_det.state;
            pc_detect_sample(&s_det, &s);
            s_last_sample_us = esp_timer_get_time();
            notify = !latched(before) && latched(s_det.state);
        }
        xSemaphoreGive(s_lock);
        if (notify) {
            s_on_latch();
        }
    }
}

esp_err_t sensor_init(void (*on_latch)(void))
{
    s_on_latch = on_latch;
    s_lock = xSemaphoreCreateMutex();
    ESP_RETURN_ON_FALSE(s_lock, ESP_ERR_NO_MEM, TAG, "alloc");
    ESP_RETURN_ON_FALSE(xTaskCreate(sim_task, "sensor", 4096, NULL, 6, NULL) == pdPASS, ESP_ERR_NO_MEM, TAG, "task");
    return ESP_OK;
}

esp_err_t sensor_start(const pc_config_t *cfg)
{
    if (atomic_load(&s_tampered)) {
        return ESP_ERR_INVALID_STATE;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_cfg = *cfg;
    pc_detect_init(&s_det, cfg);
    s_last_sample_us = esp_timer_get_time();
    atomic_store(&s_running, true);
    xSemaphoreGive(s_lock);
    return ESP_OK;
}

esp_err_t sensor_stop(void)
{
    atomic_store(&s_running, false);
    return ESP_OK;
}

void sensor_tamper(void)
{
    atomic_store(&s_tampered, true);
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool notify = false;
    if (atomic_load(&s_running)) {
        pc_state_t before = s_det.state;
        pc_detect_fault(&s_det, PC_REASON_TAMPER);
        notify = !latched(before) && latched(s_det.state);
    }
    xSemaphoreGive(s_lock);
    if (notify) {
        s_on_latch();
    }
}

void sensor_snapshot(pc_telemetry_t *t)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (atomic_load(&s_running) && esp_timer_get_time() - s_last_sample_us > (int64_t)s_cfg.sensor_timeout_ms * 1000) {
        pc_detect_fault(&s_det, PC_REASON_SENSOR_TIMEOUT);
    }
    pc_detect_snapshot(&s_det, t);
    xSemaphoreGive(s_lock);
}

/* No switch loop on the simulated board: CONFIG with PC_INPUT_SWITCH is refused. */
bool sensor_has_switch(void)
{
    return false;
}
