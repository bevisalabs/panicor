#include "sensor.h"

#include <stdatomic.h>
#include <string.h>

#include "board.h"
#include "bno08x.h"
#include "esp_check.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "pc_detect.h"

static const char *TAG = "sensor";

#define MAG_MAX_HZ 100
#define READ_SLICE_MS 5
#define CMD_START 1
#define CMD_STOP 2

static bno08x_t *s_bno;
static TaskHandle_t s_task;
static SemaphoreHandle_t s_lock;    /* protects everything below */
static SemaphoreHandle_t s_done;    /* sensor task -> caller: command finished */
static void (*s_on_latch)(void);

static volatile int s_cmd;
static esp_err_t s_cmd_result;
static pc_config_t s_cfg;
static bool s_running;
static pc_detect_t s_det;
static sh2_values_t s_vals;
static int64_t s_last_sample_us;
static atomic_bool s_tampered;

/* Called with s_lock held. Returns true if the state just latched. */
static bool latch_check(pc_state_t before)
{
    bool was = before == PC_STATE_MOTION || before == PC_STATE_SENSOR_FAULT;
    bool is = s_det.state == PC_STATE_MOTION || s_det.state == PC_STATE_SENSOR_FAULT;
    return !was && is;
}

static void fault(uint16_t reason)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    pc_state_t before = s_det.state;
    bool notify = false;
    if (s_running) {
        pc_detect_fault(&s_det, reason);
        notify = latch_check(before);
    }
    xSemaphoreGive(s_lock);
    if (notify) {
        ESP_LOGW(TAG, "sensor fault 0x%02x", reason);
        s_on_latch();
    }
}

static void on_report(void *ctx, uint8_t id, const sh2_values_t *v)
{
    bool *latched = ctx;
    if (id != SH2_GYRO_CAL) {
        return; /* other reports only update the latest values */
    }
    pc_sample_t s;
    memcpy(s.gyro, v->gyro, sizeof(s.gyro));
    memcpy(s.lin_accel, v->lin_accel, sizeof(s.lin_accel));
    memcpy(s.gravity, v->gravity, sizeof(s.gravity));
    memcpy(s.mag, v->mag, sizeof(s.mag));
    memcpy(s.mag_raw, v->mag_raw, sizeof(s.mag_raw));
    memcpy(s.quat, v->quat, sizeof(s.quat));
    pc_state_t before = s_det.state;
    pc_detect_sample(&s_det, &s);
    s_last_sample_us = esp_timer_get_time();
    *latched |= latch_check(before);
}

static esp_err_t configure(const pc_config_t *cfg)
{
    bno08x_product_id_t id;
    ESP_RETURN_ON_ERROR(bno08x_reset(s_bno, &id), TAG, "reset");
    ESP_LOGI(TAG, "BNO08x sw %u.%u.%u part %lu build %lu, reset cause %u", id.sw_major, id.sw_minor,
             id.sw_patch, (unsigned long)id.sw_part, (unsigned long)id.sw_build, id.reset_cause);
    uint32_t us = 1000000u / cfg->sensor_rate_hz;
    uint32_t mag_us = cfg->sensor_rate_hz > MAG_MAX_HZ ? 1000000u / MAG_MAX_HZ : us;
    /* The gyro report is the sample clock, so enable it last: all other values are present
     * from the first sample on. */
    static const uint8_t reports[] = {SH2_LINEAR_ACCEL, SH2_GRAVITY, SH2_ROTATION_VECTOR, SH2_MAG_CAL,
                                      SH2_MAG_UNCAL, SH2_GYRO_CAL};
    for (size_t i = 0; i < sizeof(reports); i++) {
        bool mag = reports[i] == SH2_MAG_CAL || reports[i] == SH2_MAG_UNCAL;
        uint32_t interval = mag ? mag_us : us;
        ESP_RETURN_ON_ERROR(bno08x_enable_report(s_bno, reports[i], interval), TAG, "enable 0x%02x", reports[i]);
    }
    return ESP_OK;
}

static void standby(void)
{
    esp_err_t err = bno08x_standby(s_bno);
    if (err != ESP_OK) {
        /* Harmless: the next run resets the sensor anyway. */
        ESP_LOGW(TAG, "standby: %s", esp_err_to_name(err));
    }
}

static void handle_command(void)
{
    int cmd = s_cmd;
    s_cmd = 0;
    if (cmd == CMD_START) {
        xSemaphoreTake(s_lock, portMAX_DELAY);
        s_running = false;
        xSemaphoreGive(s_lock);
        esp_err_t err = configure(&s_cfg);
        xSemaphoreTake(s_lock, portMAX_DELAY);
        if (err == ESP_OK) {
            memset(&s_vals, 0, sizeof(s_vals));
            pc_detect_init(&s_det, &s_cfg);
            s_last_sample_us = esp_timer_get_time();
            s_running = true;
        } else {
            standby();
        }
        xSemaphoreGive(s_lock);
        s_cmd_result = err;
    } else if (cmd == CMD_STOP) {
        xSemaphoreTake(s_lock, portMAX_DELAY);
        s_running = false;
        xSemaphoreGive(s_lock);
        standby();
        s_cmd_result = ESP_OK;
    }
    xSemaphoreGive(s_done);
}

static void sensor_task(void *arg)
{
    (void)arg;
    static uint8_t cargo[SHTP_MAX_CARGO];
    for (;;) {
        if (s_cmd) {
            handle_command();
            continue;
        }
        if (!s_running) {
            ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
            continue;
        }
        shtp_header_t hdr;
        size_t len;
        /* Short slices keep commands responsive; the timeout itself is the stale check below. */
        esp_err_t err = bno08x_read(s_bno, pdMS_TO_TICKS(READ_SLICE_MS), &hdr, cargo, sizeof(cargo), &len);
        if (s_cmd) {
            continue;
        }
        if (err == ESP_ERR_TIMEOUT) {
            /* nothing this slice */
        } else if (err != ESP_OK) {
            fault(PC_REASON_SENSOR_ERROR);
        } else if (hdr.channel == SHTP_CH_EXECUTABLE && len >= 1 && cargo[0] == SHTP_EXEC_RESET_COMPLETE) {
            /* The sensor rebooted on its own: reports and calibration state are gone. */
            fault(PC_REASON_SENSOR_RESET);
        } else if (hdr.channel == SHTP_CH_REPORTS || hdr.channel == SHTP_CH_WAKE_REPORTS) {
            bool latched = false;
            xSemaphoreTake(s_lock, portMAX_DELAY);
            int n = s_running ? sh2_parse_input_reports(cargo, len, &s_vals, on_report, &latched) : 0;
            xSemaphoreGive(s_lock);
            if (n < 0 || hdr.continuation) {
                fault(PC_REASON_SENSOR_ERROR);
            } else if (latched) {
                s_on_latch();
            }
        }
        /* Channel 2 (control responses) and others are ignored. */

        xSemaphoreTake(s_lock, portMAX_DELAY);
        bool stale = s_running && esp_timer_get_time() - s_last_sample_us > (int64_t)s_cfg.sensor_timeout_ms * 1000;
        xSemaphoreGive(s_lock);
        if (stale) {
            fault(PC_REASON_SENSOR_TIMEOUT); /* reports arrive, but no gyro samples */
        }
    }
}

esp_err_t sensor_init(void (*on_latch)(void))
{
    s_on_latch = on_latch;
    s_lock = xSemaphoreCreateMutex();
    s_done = xSemaphoreCreateBinary();
    ESP_RETURN_ON_FALSE(s_lock && s_done, ESP_ERR_NO_MEM, TAG, "alloc");
    const bno08x_pins_t pins = {
        .host = BOARD_BNO_SPI_HOST,
        .sck = BOARD_BNO_SCK,
        .mosi = BOARD_BNO_MOSI,
        .miso = BOARD_BNO_MISO,
        .cs = BOARD_BNO_CS,
        .intn = BOARD_BNO_INT,
        .rst = BOARD_BNO_RST,
        .wake = BOARD_BNO_WAKE,
        .bootn = BOARD_BNO_BOOTN,
        .clock_hz = BOARD_BNO_SPI_HZ,
    };
    ESP_RETURN_ON_ERROR(bno08x_create(&pins, &s_bno), TAG, "bno08x");
    BaseType_t ok = xTaskCreate(sensor_task, "sensor", 4096, NULL, 6, &s_task);
    ESP_RETURN_ON_FALSE(ok == pdPASS, ESP_ERR_NO_MEM, TAG, "task");
    /* Without NRST the sensor runs from power-up on: put it to sleep until a session. */
    sensor_stop();
    return ESP_OK;
}

static esp_err_t command(int cmd)
{
    xSemaphoreTake(s_done, 0);
    s_cmd = cmd;
    xTaskNotifyGive(s_task);
    /* Reset (<= 1.5 s), product ID (<= 0.5 s) and five Set Feature writes. */
    if (xSemaphoreTake(s_done, pdMS_TO_TICKS(3000)) != pdTRUE) {
        return ESP_ERR_TIMEOUT;
    }
    return s_cmd_result;
}

esp_err_t sensor_start(const pc_config_t *cfg)
{
    if (atomic_load(&s_tampered)) {
        return ESP_ERR_INVALID_STATE;
    }
    s_cfg = *cfg;
    return command(CMD_START);
}

void sensor_stop(void)
{
    command(CMD_STOP);
}

void sensor_tamper(void)
{
    atomic_store(&s_tampered, true);
    fault(PC_REASON_TAMPER);
}

void sensor_snapshot(pc_telemetry_t *t)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (s_running && esp_timer_get_time() - s_last_sample_us > (int64_t)s_cfg.sensor_timeout_ms * 1000) {
        pc_detect_fault(&s_det, PC_REASON_SENSOR_TIMEOUT);
    }
    pc_detect_snapshot(&s_det, t);
    xSemaphoreGive(s_lock);
}
