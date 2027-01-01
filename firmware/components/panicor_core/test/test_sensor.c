/* Host-run test of firmware/main/sensor.c (PLAN.md C33 F12): the sensor task, its command
 * handshake and the tamper path, on pthreads (sensor_host/shim.c) against a scripted fake
 * of the bno08x driver. The tests share one sensor task and run in order; the tamper test
 * is last because the tamper state is sticky. */
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "bno08x_proto.h"
#include "fake_bno.h"
#include "pc_app.h"
#include "board.h"
#include "sensor.h"

static int failures, checks;

#define CHECK(cond)                                                                                                    \
    do {                                                                                                               \
        checks++;                                                                                                      \
        if (!(cond)) {                                                                                                 \
            failures++;                                                                                                \
            fprintf(stderr, "%s:%d: FAIL %s\n", __FILE__, __LINE__, #cond);                                            \
        }                                                                                                              \
    } while (0)

static atomic_int latches;

static void on_latch(void)
{
    atomic_fetch_add(&latches, 1);
}

static void sleep_ms(int ms)
{
    struct timespec ts = {ms / 1000, (long)(ms % 1000) * 1000000L};
    nanosleep(&ts, NULL);
}

/* Wait up to `ms` for the latch count to reach `n`. */
static int wait_latches(int n, int ms)
{
    for (int i = 0; i < ms; i++) {
        if (atomic_load(&latches) >= n) {
            return 1;
        }
        sleep_ms(1);
    }
    return atomic_load(&latches) >= n;
}

static pc_config_t config(void)
{
    pc_config_t c;
    memset(&c, 0, sizeof(c));
    c.frame_rate_hz = 10;
    c.sensor_rate_hz = 100;
    c.gyro_mrad_s = 500;
    c.debounce_samples = 1;
    c.baseline_samples = 1;
    c.sensor_timeout_ms = 150;
    return c;
}

static pc_telemetry_t snapshot(void)
{
    pc_telemetry_t t;
    memset(&t, 0, sizeof(t));
    sensor_snapshot(&t);
    return t;
}

/* One calibrated gyro report (Q9 rad/s) on channel 3. */
static void push_gyro(int16_t x)
{
    uint8_t r[10] = {0x02, 0, 0, 0, (uint8_t)(x & 0xff), (uint8_t)((uint16_t)x >> 8), 0, 0, 0, 0};
    fake_bno_push(3, r, sizeof(r));
}

static void test_boot_stop(void)
{
    fake_bno_counts_t c;
    CHECK(sensor_stop() == ESP_OK);
    fake_bno_counts(&c);
    CHECK(c.standbys == 1 && c.resets == 0);
    fake_bno_set_results(ESP_OK, ESP_OK, ESP_ERR_TIMEOUT);
    CHECK(sensor_stop() == ESP_ERR_TIMEOUT); /* a sensor that does not answer fails the self-check */
    fake_bno_set_results(ESP_OK, ESP_OK, ESP_OK);
}

static void test_motion_latches(void)
{
    pc_config_t cfg = config();
    fake_bno_counts_t before, after;
    fake_bno_counts(&before);
    int l = atomic_load(&latches);
    CHECK(sensor_start(&cfg) == ESP_OK);
    fake_bno_counts(&after);
    CHECK(after.resets == before.resets + 1);
    CHECK(after.enables == before.enables + 6);
    push_gyro(0);    /* baseline */
    push_gyro(1024); /* 2 rad/s */
    CHECK(wait_latches(l + 1, 1000));
    pc_telemetry_t t = snapshot();
    CHECK(t.state == PC_STATE_MOTION);
    CHECK(t.reasons & PC_REASON_GYRO);
    CHECK(sensor_stop() == ESP_OK);
}

static void test_faults(void)
{
    pc_config_t cfg = config();
    int l = atomic_load(&latches);

    /* a new run starts from a fresh detector */
    CHECK(sensor_start(&cfg) == ESP_OK);
    pc_telemetry_t t = snapshot();
    CHECK(t.state == PC_STATE_BASELINE);
    uint8_t reset_complete[1] = {SHTP_EXEC_RESET_COMPLETE};
    fake_bno_push(SHTP_CH_EXECUTABLE, reset_complete, 1);
    CHECK(wait_latches(l + 1, 1000));
    t = snapshot();
    CHECK(t.state == PC_STATE_SENSOR_FAULT && (t.reasons & PC_REASON_SENSOR_RESET));

    CHECK(sensor_start(&cfg) == ESP_OK);
    fake_bno_push_error(ESP_FAIL);
    CHECK(wait_latches(l + 2, 1000));
    t = snapshot();
    CHECK(t.state == PC_STATE_SENSOR_FAULT && (t.reasons & PC_REASON_SENSOR_ERROR));

    /* reports arrive, but no gyro sample: the sensor task's stale check */
    CHECK(sensor_start(&cfg) == ESP_OK);
    uint8_t mag[10] = {0x03};
    for (int i = 0; i < 30; i++) {
        fake_bno_push(3, mag, sizeof(mag));
        sleep_ms(10);
    }
    CHECK(wait_latches(l + 3, 1000));
    t = snapshot();
    CHECK(t.state == PC_STATE_SENSOR_FAULT && (t.reasons & PC_REASON_SENSOR_TIMEOUT));
    CHECK(sensor_stop() == ESP_OK);
}

static void test_configure_failure_sleeps_the_sensor(void)
{
    pc_config_t cfg = config();
    fake_bno_counts_t before, after;
    fake_bno_counts(&before);
    fake_bno_set_results(ESP_OK, ESP_ERR_INVALID_RESPONSE, ESP_OK);
    CHECK(sensor_start(&cfg) == ESP_ERR_INVALID_RESPONSE);
    fake_bno_counts(&after);
    CHECK(after.standbys == before.standbys + 1);
    fake_bno_set_results(ESP_OK, ESP_OK, ESP_OK);
    /* not running: no stale fault from the sensor task */
    int l = atomic_load(&latches);
    sleep_ms(300);
    CHECK(atomic_load(&latches) == l);
}

static void *open_gate_later(void *arg)
{
    sleep_ms(*(int *)arg);
    fake_bno_gate(1);
    return NULL;
}

/* F3: a START that timed out for its caller finishes late; that completion must not answer
 * the following STOP. */
static void test_late_completion_does_not_answer_the_next_command(void)
{
    pc_config_t cfg = config();
    fake_bno_counts_t c;
    fake_bno_counts(&c);
    fake_bno_gate(0);
    CHECK(sensor_start(&cfg) == ESP_ERR_TIMEOUT);
    CHECK(fake_bno_wait_resets(c.resets + 1, 100));
    fake_bno_set_results(ESP_OK, ESP_OK, ESP_ERR_INVALID_RESPONSE);
    fake_bno_standby_delay(100); /* START's late completion arrives well before STOP's own */
    pthread_t th;
    int delay = 100;
    pthread_create(&th, NULL, open_gate_later, &delay);
    CHECK(sensor_stop() == ESP_ERR_INVALID_RESPONSE); /* the STOP's own result, not START's ESP_OK */
    pthread_join(th, NULL);
    fake_bno_standby_delay(0);
    fake_bno_set_results(ESP_OK, ESP_OK, ESP_OK);
    CHECK(sensor_stop() == ESP_OK);
}

static esp_err_t start_result;

static void *start_thread(void *arg)
{
    (void)arg;
    pc_config_t cfg = config();
    start_result = sensor_start(&cfg);
    return NULL;
}

/* C34 #3: the sensor label is written once into an empty user record and reported; an
 * existing label is never overwritten. */
static void test_sensor_label(void)
{
    pc_config_t cfg = config();
    uint8_t got[PC_LABEL_LEN];
    int writes = fake_bno_label_writes();
    CHECK(sensor_start(&cfg) == ESP_OK);
    sensor_label(got);
    static const uint8_t zero[PC_LABEL_LEN];
    CHECK(memcmp(got, zero, sizeof(zero)) == 0); /* empty, nothing requested */
    CHECK(sensor_stop() == ESP_OK);

    for (int i = 0; i < PC_LABEL_LEN; i++) {
        cfg.sensor_label[i] = (uint8_t)(0x10 + i);
    }
    CHECK(sensor_start(&cfg) == ESP_OK);
    sensor_label(got);
    CHECK(memcmp(got, cfg.sensor_label, PC_LABEL_LEN) == 0);
    CHECK(fake_bno_label_writes() == writes + 1);
    CHECK(sensor_stop() == ESP_OK);

    /* another label requested: the record keeps the first one */
    uint8_t first[PC_LABEL_LEN];
    memcpy(first, cfg.sensor_label, PC_LABEL_LEN);
    memset(cfg.sensor_label, 0x77, PC_LABEL_LEN);
    CHECK(sensor_start(&cfg) == ESP_OK);
    sensor_label(got);
    CHECK(memcmp(got, first, PC_LABEL_LEN) == 0);
    CHECK(fake_bno_label_writes() == writes + 1);
    CHECK(sensor_stop() == ESP_OK);
}

/* C48 (scan F2): the sensor's identity is pinned at its first start after COMMIT; a sensor
 * that reports another product ID is refused as tampered (ESP_ERR_INVALID_STATE), nothing is
 * pinned before COMMIT. */
static void test_sensor_identity(void)
{
    pc_config_t cfg = config();
    fake_bno_set_part(10004148);
    fake_store_set_committed(false);
    CHECK(sensor_start(&cfg) == ESP_OK);
    CHECK(sensor_stop() == ESP_OK);
    fake_bno_set_part(99);
    CHECK(sensor_start(&cfg) == ESP_OK); /* not committed: nothing pinned yet */
    CHECK(sensor_stop() == ESP_OK);

    fake_store_set_committed(true);
    fake_bno_set_part(10004148);
    CHECK(sensor_start(&cfg) == ESP_OK); /* pins it */
    CHECK(sensor_stop() == ESP_OK);
    CHECK(sensor_start(&cfg) == ESP_OK); /* the same sensor */
    CHECK(sensor_stop() == ESP_OK);
    fake_bno_set_part(10004149);
    CHECK(sensor_start(&cfg) == ESP_ERR_INVALID_STATE); /* another sensor */
    fake_bno_set_part(10004148);
    CHECK(sensor_start(&cfg) == ESP_OK);
    CHECK(sensor_stop() == ESP_OK);
    fake_store_set_committed(false);
}

/* C34 #5: the switch loop. Closed (low) is quiet; open (high) for longer than the debounce
 * latches MOTION with PC_REASON_SWITCH, but only when CONFIG asks for it. */
static void test_switch_loop(void)
{
    CHECK(sensor_has_switch());
    pc_config_t cfg = config();
    cfg.sensor_timeout_ms = 5000; /* no sensor samples needed here: no stale fault meanwhile */
    int l = atomic_load(&latches);

    /* not requested: an open input (nothing wired, pulled up) is ignored */
    fake_gpio_set(BOARD_SWITCH, 1);
    CHECK(sensor_start(&cfg) == ESP_OK);
    push_gyro(0);
    sleep_ms(100);
    CHECK(atomic_load(&latches) == l);
    CHECK(sensor_stop() == ESP_OK);

    /* requested, loop closed: quiet; a 5 ms bounce does not count */
    cfg.inputs = PC_INPUT_SWITCH;
    fake_gpio_set(BOARD_SWITCH, 0);
    CHECK(sensor_start(&cfg) == ESP_OK);
    push_gyro(0);
    sleep_ms(60);
    fake_gpio_set(BOARD_SWITCH, 1);
    sleep_ms(5);
    fake_gpio_set(BOARD_SWITCH, 0);
    sleep_ms(60);
    CHECK(atomic_load(&latches) == l);
    CHECK(snapshot().state != PC_STATE_MOTION);

    /* opened for good */
    fake_gpio_set(BOARD_SWITCH, 1);
    CHECK(wait_latches(l + 1, 1000));
    pc_telemetry_t t = snapshot();
    CHECK(t.state == PC_STATE_MOTION && (t.reasons & PC_REASON_SWITCH));
    CHECK(sensor_stop() == ESP_OK);
    fake_gpio_set(BOARD_SWITCH, 0);
}

/* F2: a tamper event while the sensor is being configured latches as soon as the run starts. */
static void test_tamper_during_configure(void)
{
    fake_bno_counts_t c;
    fake_bno_counts(&c);
    int l = atomic_load(&latches);
    fake_bno_gate(0);
    pthread_t th;
    pthread_create(&th, NULL, start_thread, NULL);
    CHECK(fake_bno_wait_resets(c.resets + 1, 1000));
    sensor_tamper();
    sleep_ms(20);
    CHECK(atomic_load(&latches) == l); /* not running yet: nothing to latch */
    fake_bno_gate(1);
    pthread_join(th, NULL);
    CHECK(start_result == ESP_OK);
    CHECK(wait_latches(l + 1, 1000));
    push_gyro(0);
    sleep_ms(20);
    pc_telemetry_t t = snapshot();
    CHECK(t.state == PC_STATE_SENSOR_FAULT && (t.reasons & PC_REASON_TAMPER));
    CHECK(sensor_stop() == ESP_OK);

    pc_config_t cfg = config();
    fake_bno_counts(&c);
    CHECK(sensor_start(&cfg) == ESP_ERR_INVALID_STATE);
    fake_bno_counts_t after;
    fake_bno_counts(&after);
    CHECK(after.resets == c.resets); /* the sensor is not even contacted */
}

int main(void)
{
    CHECK(sensor_init(on_latch) == ESP_OK);
    test_boot_stop();
    test_motion_latches();
    test_faults();
    test_configure_failure_sleeps_the_sensor();
    test_late_completion_does_not_answer_the_next_command();
    test_sensor_label();
    test_switch_loop();
    test_sensor_identity();
    test_tamper_during_configure(); /* last: latches the tamper flag for good */
    printf("test_sensor: %d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
