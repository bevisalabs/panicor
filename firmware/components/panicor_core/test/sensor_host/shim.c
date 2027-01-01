/* Host shim: FreeRTOS on pthreads, esp_timer, logging and a scripted fake of the bno08x
 * driver, so that firmware/main/sensor.c runs unchanged in test_sensor.c. */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "bno08x.h" /* the real driver interface; implemented by the fake below */
#include "esp_err.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "fake_bno.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

static uint64_t mono_us(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000u + (uint64_t)ts.tv_nsec / 1000u;
}

static uint64_t t0_us;
__attribute__((constructor)) static void start_clock(void)
{
    t0_us = mono_us();
}

int64_t esp_timer_get_time(void)
{
    return (int64_t)(mono_us() - t0_us);
}

TickType_t xTaskGetTickCount(void)
{
    return (TickType_t)((mono_us() - t0_us) / 1000u);
}

const char *esp_err_to_name(esp_err_t err)
{
    static char buf[16];
    snprintf(buf, sizeof(buf), "0x%x", (unsigned)err);
    return buf;
}

void shim_log(const char *level, const char *tag, const char *fmt, ...)
{
    if (!getenv("SENSOR_TEST_VERBOSE")) {
        return;
    }
    va_list ap;
    va_start(ap, fmt);
    fprintf(stderr, "%s %s: ", level, tag);
    vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
    va_end(ap);
}

/* Absolute CLOCK_MONOTONIC deadline `ms` from now (pthread conds use that clock below). */
static struct timespec deadline(uint32_t ms)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    ts.tv_sec += ms / 1000;
    ts.tv_nsec += (long)(ms % 1000) * 1000000L;
    if (ts.tv_nsec >= 1000000000L) {
        ts.tv_sec++;
        ts.tv_nsec -= 1000000000L;
    }
    return ts;
}

static void cond_init(pthread_cond_t *c)
{
    pthread_condattr_t a;
    pthread_condattr_init(&a);
    pthread_condattr_setclock(&a, CLOCK_MONOTONIC);
    pthread_cond_init(c, &a);
    pthread_condattr_destroy(&a);
}

/* Wait on `c` until `ready(arg)`, at most `ticks` (portMAX_DELAY: forever). Holds `m`. */
static bool wait_until(pthread_cond_t *c, pthread_mutex_t *m, TickType_t ticks, bool (*ready)(void *), void *arg)
{
    struct timespec end = deadline(ticks == portMAX_DELAY ? 0 : ticks);
    while (!ready(arg)) {
        if (ticks == portMAX_DELAY) {
            pthread_cond_wait(c, m);
        } else if (pthread_cond_timedwait(c, m, &end) == ETIMEDOUT) {
            return ready(arg);
        }
    }
    return true;
}

/* ---- semaphores (a mutex is a binary semaphore that starts given; no ownership) ---- */

struct shim_sem {
    pthread_mutex_t m;
    pthread_cond_t c;
    int count;
};

static SemaphoreHandle_t sem_new(int count)
{
    SemaphoreHandle_t s = calloc(1, sizeof(*s));
    pthread_mutex_init(&s->m, NULL);
    cond_init(&s->c);
    s->count = count;
    return s;
}

SemaphoreHandle_t xSemaphoreCreateMutex(void)
{
    return sem_new(1);
}

SemaphoreHandle_t xSemaphoreCreateBinary(void)
{
    return sem_new(0);
}

static bool sem_ready(void *arg)
{
    return ((SemaphoreHandle_t)arg)->count > 0;
}

BaseType_t xSemaphoreTake(SemaphoreHandle_t s, TickType_t ticks)
{
    pthread_mutex_lock(&s->m);
    bool ok = wait_until(&s->c, &s->m, ticks, sem_ready, s);
    if (ok) {
        s->count--;
    }
    pthread_mutex_unlock(&s->m);
    return ok ? pdTRUE : pdFALSE;
}

BaseType_t xSemaphoreGive(SemaphoreHandle_t s)
{
    pthread_mutex_lock(&s->m);
    bool ok = s->count == 0;
    if (ok) {
        s->count = 1;
        pthread_cond_broadcast(&s->c);
    }
    pthread_mutex_unlock(&s->m);
    return ok ? pdTRUE : pdFALSE;
}

/* ---- tasks and direct-to-task notifications ---- */

struct shim_task {
    pthread_t thread;
    pthread_mutex_t m;
    pthread_cond_t c;
    uint32_t notified;
    TaskFunction_t fn;
    void *arg;
};

static __thread struct shim_task *current;

static void *task_main(void *arg)
{
    struct shim_task *t = arg;
    current = t;
    t->fn(t->arg);
    return NULL;
}

BaseType_t xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t prio,
                       TaskHandle_t *out)
{
    (void)name, (void)stack, (void)prio;
    struct shim_task *t = calloc(1, sizeof(*t));
    pthread_mutex_init(&t->m, NULL);
    cond_init(&t->c);
    t->fn = fn;
    t->arg = arg;
    if (out) {
        *out = t;
    }
    if (pthread_create(&t->thread, NULL, task_main, t) != 0) {
        return pdFALSE;
    }
    pthread_detach(t->thread);
    return pdPASS;
}

BaseType_t xTaskNotifyGive(TaskHandle_t t)
{
    pthread_mutex_lock(&t->m);
    t->notified++;
    pthread_cond_broadcast(&t->c);
    pthread_mutex_unlock(&t->m);
    return pdPASS;
}

static bool notified(void *arg)
{
    return ((struct shim_task *)arg)->notified > 0;
}

uint32_t ulTaskNotifyTake(BaseType_t clear, TickType_t ticks)
{
    struct shim_task *t = current;
    pthread_mutex_lock(&t->m);
    wait_until(&t->c, &t->m, ticks, notified, t);
    uint32_t v = t->notified;
    if (v) {
        t->notified = clear ? 0 : v - 1;
    }
    pthread_mutex_unlock(&t->m);
    return v;
}

/* ---- GPIO: levels set by the test (pulled up: 1 until set) ---- */

static atomic_int gpio_level[32];
static atomic_int gpio_configured[32];

int gpio_config(const gpio_config_t *c)
{
    for (int i = 0; i < 32; i++) {
        if (c->pin_bit_mask & (1ULL << i)) {
            atomic_store(&gpio_configured[i], 1);
            if (c->pull_up_en) {
                atomic_store(&gpio_level[i], 1);
            }
        }
    }
    return 0;
}

int gpio_get_level(gpio_num_t n)
{
    return n >= 0 && n < 32 && atomic_load(&gpio_configured[n]) ? atomic_load(&gpio_level[n]) : 0;
}

void fake_gpio_set(gpio_num_t n, int level)
{
    if (n >= 0 && n < 32) {
        atomic_store(&gpio_level[n], level);
    }
}

/* ---- fake bno08x driver ---- */

#define QUEUE_MAX 32

typedef struct {
    esp_err_t err;
    uint8_t channel;
    uint8_t cargo[SHTP_MAX_CARGO];
    size_t len;
} packet_t;

static struct {
    pthread_mutex_t m;
    pthread_cond_t c;
    fake_bno_counts_t counts;
    esp_err_t reset_err, enable_err, standby_err;
    uint32_t part; /* product ID part number the next reset reports */
    bool gate_closed;
    int standby_delay_ms;
    packet_t queue[QUEUE_MAX];
    size_t head, n;
} fb = {.m = PTHREAD_MUTEX_INITIALIZER};

struct bno08x {
    int unused;
};

__attribute__((constructor)) static void fake_init(void)
{
    cond_init(&fb.c);
}

esp_err_t bno08x_create(const bno08x_pins_t *pins, bno08x_t **out)
{
    (void)pins;
    static struct bno08x dev;
    *out = &dev;
    return ESP_OK;
}

static bool gate_open(void *arg)
{
    (void)arg;
    return !fb.gate_closed;
}

esp_err_t bno08x_reset(bno08x_t *b, bno08x_product_id_t *id)
{
    (void)b;
    memset(id, 0, sizeof(*id));
    pthread_mutex_lock(&fb.m);
    id->sw_part = fb.part;
    fb.counts.resets++;
    pthread_cond_broadcast(&fb.c);
    wait_until(&fb.c, &fb.m, portMAX_DELAY, gate_open, NULL);
    esp_err_t err = fb.reset_err;
    fb.n = 0; /* a reset drops whatever the sensor had queued */
    pthread_mutex_unlock(&fb.m);
    return err;
}

esp_err_t bno08x_standby(bno08x_t *b)
{
    (void)b;
    pthread_mutex_lock(&fb.m);
    fb.counts.standbys++;
    esp_err_t err = fb.standby_err;
    int delay = fb.standby_delay_ms;
    pthread_mutex_unlock(&fb.m);
    struct timespec ts = {delay / 1000, (long)(delay % 1000) * 1000000L};
    nanosleep(&ts, NULL);
    return err;
}

esp_err_t bno08x_enable_report(bno08x_t *b, uint8_t report_id, uint32_t interval_us)
{
    (void)b, (void)report_id, (void)interval_us;
    pthread_mutex_lock(&fb.m);
    fb.counts.enables++;
    esp_err_t err = fb.enable_err;
    pthread_mutex_unlock(&fb.m);
    return err;
}

/* The user record: empty as on a factory part until written (effective at once here). */
static uint32_t frs_user[4];
static size_t frs_user_len;
static int frs_writes;

esp_err_t bno08x_frs_read(bno08x_t *b, uint16_t type, uint32_t *words, size_t cap, size_t *n)
{
    (void)b;
    pthread_mutex_lock(&fb.m);
    *n = 0;
    if (type == SH2_FRS_USER_RECORD) {
        for (size_t i = 0; i < frs_user_len && i < cap; i++) {
            words[i] = frs_user[i];
        }
        *n = frs_user_len < cap ? frs_user_len : cap;
    }
    pthread_mutex_unlock(&fb.m);
    return ESP_OK;
}

esp_err_t bno08x_frs_write(bno08x_t *b, uint16_t type, const uint32_t *words, size_t n)
{
    (void)b;
    if (type != SH2_FRS_USER_RECORD || n > 4) {
        return ESP_ERR_INVALID_RESPONSE;
    }
    pthread_mutex_lock(&fb.m);
    memcpy(frs_user, words, n * sizeof(uint32_t));
    frs_user_len = n;
    frs_writes++;
    pthread_mutex_unlock(&fb.m);
    return ESP_OK;
}

int bno08x_frs_status(bno08x_t *b)
{
    (void)b;
    return 3;
}

void fake_bno_set_label(const uint32_t words[4], size_t n)
{
    pthread_mutex_lock(&fb.m);
    memcpy(frs_user, words, n * sizeof(uint32_t));
    frs_user_len = n;
    pthread_mutex_unlock(&fb.m);
}

int fake_bno_label_writes(void)
{
    pthread_mutex_lock(&fb.m);
    int w = frs_writes;
    pthread_mutex_unlock(&fb.m);
    return w;
}

static bool queued(void *arg)
{
    (void)arg;
    return fb.n > 0;
}

esp_err_t bno08x_read(bno08x_t *b, TickType_t timeout, shtp_header_t *hdr, uint8_t *cargo, size_t cap,
                      size_t *cargo_len)
{
    (void)b;
    pthread_mutex_lock(&fb.m);
    if (!wait_until(&fb.c, &fb.m, timeout, queued, NULL)) {
        pthread_mutex_unlock(&fb.m);
        return ESP_ERR_TIMEOUT;
    }
    packet_t *p = &fb.queue[fb.head];
    fb.head = (fb.head + 1) % QUEUE_MAX;
    fb.n--;
    esp_err_t err = p->err;
    if (err == ESP_OK) {
        size_t n = p->len < cap ? p->len : cap;
        memset(hdr, 0, sizeof(*hdr));
        hdr->channel = p->channel;
        hdr->length = (uint16_t)(SHTP_HEADER_LEN + p->len);
        memcpy(cargo, p->cargo, n);
        *cargo_len = n;
    }
    pthread_mutex_unlock(&fb.m);
    return err;
}

void fake_bno_counts(fake_bno_counts_t *out)
{
    pthread_mutex_lock(&fb.m);
    *out = fb.counts;
    pthread_mutex_unlock(&fb.m);
}

void fake_bno_set_results(esp_err_t reset, esp_err_t enable, esp_err_t standby)
{
    pthread_mutex_lock(&fb.m);
    fb.reset_err = reset;
    fb.enable_err = enable;
    fb.standby_err = standby;
    pthread_mutex_unlock(&fb.m);
}

void fake_bno_standby_delay(int ms)
{
    pthread_mutex_lock(&fb.m);
    fb.standby_delay_ms = ms;
    pthread_mutex_unlock(&fb.m);
}

void fake_bno_gate(int open)
{
    pthread_mutex_lock(&fb.m);
    fb.gate_closed = !open;
    pthread_cond_broadcast(&fb.c);
    pthread_mutex_unlock(&fb.m);
}

static bool resets_reached(void *arg)
{
    return fb.counts.resets >= *(int *)arg;
}

int fake_bno_wait_resets(int n, int ms)
{
    pthread_mutex_lock(&fb.m);
    bool ok = wait_until(&fb.c, &fb.m, (TickType_t)ms, resets_reached, &n);
    pthread_mutex_unlock(&fb.m);
    return ok;
}

static void push(const packet_t *p)
{
    pthread_mutex_lock(&fb.m);
    if (fb.n < QUEUE_MAX) {
        fb.queue[(fb.head + fb.n) % QUEUE_MAX] = *p;
        fb.n++;
        pthread_cond_broadcast(&fb.c);
    }
    pthread_mutex_unlock(&fb.m);
}

void fake_bno_push(uint8_t channel, const uint8_t *cargo, size_t len)
{
    packet_t p = {0};
    p.channel = channel;
    p.len = len < sizeof(p.cargo) ? len : sizeof(p.cargo);
    memcpy(p.cargo, cargo, p.len);
    push(&p);
}

void fake_bno_push_error(esp_err_t err)
{
    packet_t p = {.err = err};
    push(&p);
}

void fake_bno_flush(void)
{
    pthread_mutex_lock(&fb.m);
    fb.n = 0;
    pthread_mutex_unlock(&fb.m);
}

void fake_bno_set_part(uint32_t part)
{
    pthread_mutex_lock(&fb.m);
    fb.part = part;
    pthread_mutex_unlock(&fb.m);
}

/* ---- the store, as far as sensor.c uses it (the sensor identity pin, C48) ---- */
#include "nvs.h"
#include "store.h"

static bool s_committed;
static uint8_t s_blob[64];
static size_t s_blob_len; /* 0: none */

void fake_store_set_committed(bool c)
{
    s_committed = c;
    s_blob_len = 0;
}

bool store_committed(void)
{
    return s_committed;
}

esp_err_t store_get_blob(store_blob_t which, uint8_t *der, size_t cap, size_t *len)
{
    if (which != STORE_SENSOR_ID || s_blob_len == 0) {
        return ESP_ERR_NVS_NOT_FOUND;
    }
    if (s_blob_len > cap) {
        return ESP_ERR_INVALID_SIZE;
    }
    memcpy(der, s_blob, s_blob_len);
    *len = s_blob_len;
    return ESP_OK;
}

esp_err_t store_set_blob(store_blob_t which, const uint8_t *der, size_t len)
{
    if (which != STORE_SENSOR_ID || len > sizeof(s_blob)) {
        return ESP_ERR_INVALID_ARG;
    }
    memcpy(s_blob, der, len);
    s_blob_len = len;
    return ESP_OK;
}
