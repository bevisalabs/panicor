#include "sensor.h"

#include <stdatomic.h>
#include <string.h>

#include "board.h"
#include "bno08x.h"
#include "nvs.h"
#include "store.h"
#include "esp_check.h"
#include "esp_log.h"
#include "soc/soc_caps.h"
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
/* An open switch loop counts after this long (contact bounce, EMI on a long wire). */
#define SWITCH_DEBOUNCE_US 20000

static bno08x_t *s_bno;
static TaskHandle_t s_task;
static SemaphoreHandle_t s_lock;    /* protects everything below */
static SemaphoreHandle_t s_done;    /* sensor task -> caller: command finished */
static void (*s_on_latch)(void);

/* Commands to the sensor task. Each carries a sequence number: a command that timed out
 * for its caller can still finish late, and that completion must not answer the next one. */
static atomic_int s_cmd;
static uint32_t s_cmd_seq;     /* the latest command posted */
static uint32_t s_done_seq;    /* the latest command finished, with s_cmd_result */
static esp_err_t s_cmd_result;
static pc_config_t s_cfg_next; /* START's configuration, copied under s_lock */
static pc_config_t s_cfg;      /* the running configuration (stale check, snapshot) */
static bool s_running;
static pc_detect_t s_det;
static sh2_values_t s_vals;
static int64_t s_last_sample_us;
static atomic_bool s_tampered;
#ifdef BOARD_HAS_SWITCH
static int64_t s_switch_open_since; /* sensor task only; 0 = closed */
#endif
static uint8_t s_label[PC_LABEL_LEN]; /* the sensor's user record at the last start (C34 #3) */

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

void sensor_label(uint8_t out[PC_LABEL_LEN])
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    memcpy(out, s_label, PC_LABEL_LEN);
    xSemaphoreGive(s_lock);
}

bool sensor_has_switch(void)
{
#ifdef BOARD_HAS_SWITCH
    return true;
#else
    return false;
#endif
}

/* The switch loop (C34 #5), from the sensor task: s_running and s_cfg are written only by this
 * task, so they are read here without the lock. */
static void check_switch(void)
{
#ifdef BOARD_HAS_SWITCH
    if (!s_running || !(s_cfg.inputs & PC_INPUT_SWITCH) || gpio_get_level(BOARD_SWITCH) == 0) {
        s_switch_open_since = 0;
        return;
    }
    int64_t now = esp_timer_get_time();
    if (s_switch_open_since == 0) {
        s_switch_open_since = now;
        return;
    }
    if (now - s_switch_open_since < SWITCH_DEBOUNCE_US) {
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    pc_state_t before = s_det.state;
    pc_detect_motion(&s_det, PC_REASON_SWITCH);
    bool notify = latch_check(before);
    xSemaphoreGive(s_lock);
    if (notify) {
        ESP_LOGW(TAG, "switch loop open");
        s_on_latch();
    }
#endif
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

/* The sensor's user record as read at the last start (PLAN.md C34 #3): a random label the
 * enrolling host wrote once. Another BNO085, or an emulator that did not copy it, reports a
 * different one. Not a secret: anyone on the SPI bus can read and write the record. */
static bool all_zero(const uint8_t *b, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        if (b[i]) {
            return false;
        }
    }
    return true;
}

/* Read the label into s_label (all zero: empty, shorter or not readable). */
static void read_label(void)
{
    uint32_t w[PC_LABEL_LEN / 4] = {0};
    size_t n = 0;
    esp_err_t err = bno08x_frs_read(s_bno, SH2_FRS_USER_RECORD, w, PC_LABEL_LEN / 4, &n);
    memset(s_label, 0, sizeof(s_label));
    if (err != ESP_OK || n < PC_LABEL_LEN / 4) {
        if (err != ESP_OK) {
            ESP_LOGW(TAG, "sensor label: %s", esp_err_to_name(err));
        }
        return;
    }
    for (int i = 0; i < PC_LABEL_LEN; i++) {
        s_label[i] = (uint8_t)(w[i / 4] >> (8 * (i % 4)));
    }
}

/* Write `label` into the empty user record; it counts after the next reset. */
static esp_err_t write_label(const uint8_t label[PC_LABEL_LEN])
{
    uint32_t w[PC_LABEL_LEN / 4] = {0};
    for (int i = 0; i < PC_LABEL_LEN; i++) {
        w[i / 4] |= (uint32_t)label[i] << (8 * (i % 4));
    }
    return bno08x_frs_write(s_bno, SH2_FRS_USER_RECORD, w, PC_LABEL_LEN / 4);
}

/* The sensor's identity (product ID: part number, firmware version and build), pinned at its
 * first start after COMMIT; another one (a swapped part, or an emulator that does not copy
 * it) is refused as tampered (C48, scan F2). The label in the user record is the host's pin. */
#define SENSOR_ID_LEN 12
static esp_err_t check_identity(const bno08x_product_id_t *id)
{
    if (!store_committed()) {
        return ESP_OK;
    }
    uint8_t now[SENSOR_ID_LEN] = {0};
    memcpy(now, &id->sw_part, 4);
    memcpy(now + 4, &id->sw_build, 4);
    now[8] = id->sw_major;
    now[9] = id->sw_minor;
    memcpy(now + 10, &id->sw_patch, 2);
    uint8_t pinned[SENSOR_ID_LEN];
    size_t len = sizeof(pinned);
    esp_err_t err = store_get_blob(STORE_SENSOR_ID, pinned, sizeof(pinned), &len);
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        ESP_LOGI(TAG, "sensor identity pinned");
        return store_set_blob(STORE_SENSOR_ID, now, sizeof(now));
    }
    ESP_RETURN_ON_ERROR(err, TAG, "pinned sensor identity");
    if (len != SENSOR_ID_LEN || memcmp(pinned, now, SENSOR_ID_LEN) != 0) {
        ESP_LOGE(TAG, "the motion sensor is not the one pinned at enrolment: refused");
        return ESP_ERR_INVALID_STATE;
    }
    return ESP_OK;
}

static esp_err_t configure(const pc_config_t *cfg)
{
    bno08x_product_id_t id;
    ESP_RETURN_ON_ERROR(bno08x_reset(s_bno, &id), TAG, "reset");
    ESP_LOGI(TAG, "BNO08x sw %u.%u.%u part %lu build %lu, reset cause %u", id.sw_major, id.sw_minor,
             id.sw_patch, (unsigned long)id.sw_part, (unsigned long)id.sw_build, id.reset_cause);
    esp_err_t idok = check_identity(&id);
    if (idok != ESP_OK) {
        return idok; /* not through ESP_RETURN_ON_ERROR: INVALID_STATE must reach the caller */
    }
    read_label();
    if (!all_zero(cfg->sensor_label, PC_LABEL_LEN) && all_zero(s_label, PC_LABEL_LEN)) {
        /* Write-once: only into an empty record, then a reset so the sensor uses it. */
        esp_err_t err = write_label(cfg->sensor_label);
        if (err == ESP_OK) {
            ESP_RETURN_ON_ERROR(bno08x_reset(s_bno, &id), TAG, "reset after the label");
            read_label();
        }
        ESP_LOGW(TAG, "sensor label written: %s (FRS status %d)", err == ESP_OK ? "ok" : esp_err_to_name(err),
                 bno08x_frs_status(s_bno));
    }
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

static esp_err_t standby(void)
{
    esp_err_t err = bno08x_standby(s_bno);
    if (err != ESP_OK) {
        /* For a session harmless (the next run resets the sensor anyway); at boot it is the
         * sign that the sensor does not answer. */
        ESP_LOGW(TAG, "standby: %s", esp_err_to_name(err));
    }
    return err;
}

static void handle_command(void)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    int cmd = atomic_exchange(&s_cmd, 0);
    uint32_t seq = s_cmd_seq;
    pc_config_t cfg = s_cfg_next;
    s_running = false;
    xSemaphoreGive(s_lock);

    esp_err_t err = ESP_OK;
    bool latched = false;
    if (cmd == CMD_START) {
        /* Configured without the lock: it takes seconds, and fault() (tamper) needs the lock. */
        err = configure(&cfg);
        if (err == ESP_OK) {
            xSemaphoreTake(s_lock, portMAX_DELAY);
            s_cfg = cfg;
            memset(&s_vals, 0, sizeof(s_vals));
            pc_detect_init(&s_det, &s_cfg);
            s_last_sample_us = esp_timer_get_time();
            s_running = true;
            /* A tamper event during configure() found the sensor not running and could not
             * latch: apply it now, before the first sample counts. */
            if (atomic_load(&s_tampered)) {
                pc_detect_fault(&s_det, PC_REASON_TAMPER);
                latched = true;
            }
            xSemaphoreGive(s_lock);
        }
    }
    if (cmd == CMD_STOP) {
        err = standby();
    } else if (err != ESP_OK) {
        standby();
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_done_seq = seq;
    s_cmd_result = err;
    xSemaphoreGive(s_lock);
    xSemaphoreGive(s_done);
    if (latched) {
        s_on_latch();
    }
}

static void sensor_task(void *arg)
{
    (void)arg;
    static uint8_t cargo[SHTP_MAX_CARGO];
    for (;;) {
        if (atomic_load(&s_cmd)) {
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
        if (atomic_load(&s_cmd)) {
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
        check_switch();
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
#ifdef BOARD_HAS_SWITCH
    const gpio_config_t sw = {
        .pin_bit_mask = 1ULL << BOARD_SWITCH,
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
        .pull_down_en = GPIO_PULLDOWN_DISABLE,
        .intr_type = GPIO_INTR_DISABLE,
#if SOC_GPIO_SUPPORT_PIN_HYS_FILTER
        .hys_ctrl_mode = GPIO_HYS_SOFT_ENABLE, /* C45: input hysteresis against glitches */
#endif
    };
    ESP_RETURN_ON_ERROR(gpio_config(&sw), TAG, "switch input");
#endif
    BaseType_t ok = xTaskCreate(sensor_task, "sensor", 4096, NULL, 6, &s_task);
    ESP_RETURN_ON_FALSE(ok == pdPASS, ESP_ERR_NO_MEM, TAG, "task");
    /* Without NRST the sensor runs from power-up on: the caller puts it to sleep
     * (sensor_stop) until a session. */
    return ESP_OK;
}

/* Worst case of START: draining the old reports (64 x 20 ms), the reset command (0.2 s), the
 * reset itself (1.5 s + 0.3 s), the product ID (0.6 s), the label read (0.5 s) and six Set
 * Feature writes (0.2 s each): about 5.6 s; once in the dongle's life the label write (1 s)
 * and a second reset with read (3 s) on top. The host test (test_sensor.c) shortens it. */
#ifndef COMMAND_TIMEOUT_MS
#define COMMAND_TIMEOUT_MS 10000
#endif

static esp_err_t command(int cmd, const pc_config_t *cfg)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    uint32_t seq = ++s_cmd_seq;
    if (cfg) {
        s_cfg_next = *cfg;
    }
    atomic_store(&s_cmd, cmd);
    xSemaphoreGive(s_lock);
    xTaskNotifyGive(s_task);
    TickType_t end = xTaskGetTickCount() + pdMS_TO_TICKS(COMMAND_TIMEOUT_MS);
    for (;;) {
        TickType_t now = xTaskGetTickCount();
        if ((int32_t)(end - now) <= 0 || xSemaphoreTake(s_done, end - now) != pdTRUE) {
            return ESP_ERR_TIMEOUT;
        }
        xSemaphoreTake(s_lock, portMAX_DELAY);
        bool mine = s_done_seq == seq;
        esp_err_t r = s_cmd_result;
        xSemaphoreGive(s_lock);
        if (mine) {
            return r;
        }
        /* a late completion of an earlier command: keep waiting for this one */
    }
}

esp_err_t sensor_start(const pc_config_t *cfg)
{
    if (atomic_load(&s_tampered)) {
        return ESP_ERR_INVALID_STATE;
    }
    return command(CMD_START, cfg);
}

esp_err_t sensor_stop(void)
{
    return command(CMD_STOP, NULL);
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
