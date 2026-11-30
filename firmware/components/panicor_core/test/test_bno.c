/* Host-run tests of the BNO08x protocol driver (bno08x_core.c) against an emulated sensor.
 * Build and run: make -C firmware/components/panicor_core/test
 *
 * The fake hub runs in virtual time and models what the driver must cope with:
 *   - an output queue that drives H_INTN; WAKE low also asserts it;
 *   - a software reset that takes effect only after RESET_DELAY_MS, so packets queued before
 *     it stay readable until then (a stale "reset complete" from power-up included);
 *   - a reboot after BOOT_MS that samples PS0/WAKE (must be high: SPI strap) and queues
 *     advertisement, "reset complete" and the init message;
 *   - an optional continuous report stream, sleep, an NRST line and a dead sensor. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bno08x_core.h"
#include "bno08x_proto.h"

static int failures;
static int checks;

#define CHECK(cond)                                                                                \
    do {                                                                                           \
        checks++;                                                                                  \
        if (!(cond)) {                                                                             \
            failures++;                                                                            \
            fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #cond);               \
        }                                                                                          \
    } while (0)

#define RESET_DELAY_MS 2
#define BOOT_MS 94
#define REPORT_MS 10
#define QMAX 128

typedef struct {
    uint8_t ch;
    uint8_t len;
    uint8_t data[24];
} pkt_t;

typedef struct {
    uint32_t now;
    int cs, wake, rst;
    pkt_t q[QMAX];
    int qn;
    uint8_t seq[6];
    /* current transaction */
    uint8_t out[BNOC_XFER_MAX];
    size_t out_pos;
    uint8_t in[BNOC_XFER_MAX];
    size_t in_len;
    /* hub state */
    bool booted, booting, reset_pending, asleep, held, dead, stream;
    uint32_t boot_at, reset_at, next_report;
    uint8_t cause;
    int generation;
    bool strap_ok;
    /* what the host did */
    int reset_cmds, sleep_cmds, set_features, id_requests, frs_reads;
    /* FRS: the serial number record (0: empty) and a user record of up to 3 words */
    uint32_t serial;
    uint32_t user[4];
    uint8_t user_len;
    /* FRS write in progress: type, length, words received */
    bool writing, write_refused, write_valid_after; /* 0 then 8 instead of 3 */
    uint16_t w_type;
    uint8_t w_len, w_got;
    uint32_t w_buf[4];
    int frs_writes;
    int id_request_generation;
    uint8_t last_feature;
    uint32_t last_interval;
} hub_t;

static void push(hub_t *h, uint8_t ch, const uint8_t *data, uint8_t len)
{
    if (h->qn < QMAX) {
        pkt_t *p = &h->q[h->qn++];
        p->ch = ch;
        p->len = len;
        memcpy(p->data, data, len);
    }
}

static void boot_messages(hub_t *h)
{
    static const uint8_t adv[] = {0x00, 0x01, 0x02};
    static const uint8_t rc[] = {SHTP_EXEC_RESET_COMPLETE};
    static const uint8_t init[] = {0xF1, 0x84, 0x00};
    push(h, 0, adv, sizeof(adv));
    push(h, SHTP_CH_EXECUTABLE, rc, sizeof(rc));
    push(h, SHTP_CH_CONTROL, init, sizeof(init));
}

static void start_boot(hub_t *h, uint8_t cause)
{
    h->qn = 0;
    h->booted = false;
    h->booting = true;
    h->boot_at = h->now + BOOT_MS;
    h->asleep = false;
    h->stream = false; /* reports are off after a reset until enabled again */
    h->cause = cause;
    h->generation++;
}

static void tick(hub_t *h)
{
    if (h->dead || h->held) {
        return;
    }
    if (h->reset_pending && h->now >= h->reset_at + RESET_DELAY_MS) {
        h->reset_pending = false;
        start_boot(h, 2); /* internal */
    }
    if (h->booting && h->now >= h->boot_at) {
        h->strap_ok &= h->wake == 1; /* PS0 sampled at boot */
        h->booting = false;
        h->booted = true;
        boot_messages(h);
    }
    if (h->stream && h->booted && !h->asleep && h->now >= h->next_report) {
        static const uint8_t gyro[10] = {SH2_GYRO_CAL};
        push(h, SHTP_CH_REPORTS, gyro, sizeof(gyro));
        h->next_report = h->now + REPORT_MS;
    }
}

static bool intn(hub_t *h)
{
    return !h->dead && !h->held && h->booted && (h->qn > 0 || h->wake == 0);
}

static void host_packet(hub_t *h, uint8_t ch, const uint8_t *c, size_t n)
{
    if (ch == SHTP_CH_EXECUTABLE && n >= 1) {
        if (c[0] == SHTP_EXEC_CMD_RESET) {
            h->reset_cmds++;
            h->reset_pending = true;
            h->reset_at = h->now;
        } else if (c[0] == SHTP_EXEC_CMD_SLEEP) {
            h->sleep_cmds++;
            h->asleep = true;
        } else if (c[0] == SHTP_EXEC_CMD_ON) {
            h->asleep = false;
        }
    } else if (ch == SHTP_CH_CONTROL && n >= 1 && c[0] == SH2_PRODUCT_ID_REQUEST) {
        h->id_requests++;
        h->id_request_generation = h->generation;
        uint8_t r[16] = {SH2_PRODUCT_ID_RESPONSE, h->cause, 3, 2, 0x78, 0x56, 0x34, 0x12, 9, 0, 0, 0, 7, 0};
        push(h, SHTP_CH_CONTROL, r, sizeof(r));
    } else if (ch == SHTP_CH_CONTROL && n >= 8 && c[0] == SH2_FRS_READ_REQUEST) {
        h->frs_reads++;
        uint16_t type = (uint16_t)(c[4] | c[5] << 8);
        const uint32_t *w = NULL;
        uint8_t count = 0;
        uint8_t fail = 0;
        if (type == SH2_FRS_SERIAL_NUMBER) {
            w = &h->serial;
            count = h->serial ? 1 : 0;
        } else if (type == SH2_FRS_USER_RECORD) {
            w = h->user;
            count = h->user_len;
        } else {
            fail = 1; /* unrecognized type */
        }
        /* a packet the host must skip first */
        static const uint8_t noise[10] = {SH2_GYRO_CAL};
        push(h, SHTP_CH_REPORTS, noise, sizeof(noise));
        uint8_t off = 0;
        do {
            uint8_t k = (uint8_t)(count - off > 2 ? 2 : count - off);
            uint8_t status = fail ? 1 : count == 0 ? 5 : off + k >= count ? 3 : 0;
            uint8_t r[16] = {SH2_FRS_READ_RESPONSE, (uint8_t)(k << 4 | status), off, 0};
            for (uint8_t i = 0; i < k; i++) {
                uint32_t v = w[off + i];
                r[4 + 4 * i] = (uint8_t)v;
                r[5 + 4 * i] = (uint8_t)(v >> 8);
                r[6 + 4 * i] = (uint8_t)(v >> 16);
                r[7 + 4 * i] = (uint8_t)(v >> 24);
            }
            r[12] = (uint8_t)type;
            r[13] = (uint8_t)(type >> 8);
            push(h, SHTP_CH_CONTROL, r, sizeof(r));
            off = (uint8_t)(off + k);
        } while (off < count);
    } else if (ch == SHTP_CH_CONTROL && n >= 6 && c[0] == SH2_FRS_WRITE_REQUEST) {
        uint16_t type = (uint16_t)(c[4] | c[5] << 8);
        uint8_t len = c[2];
        uint8_t status = h->write_refused ? 11 : type != SH2_FRS_USER_RECORD ? 1 : len > 4 ? 7 : 4;
        h->writing = status == 4;
        h->w_type = type, h->w_len = len, h->w_got = 0;
        uint8_t r[4] = {SH2_FRS_WRITE_RESPONSE, status, 0, 0};
        push(h, SHTP_CH_CONTROL, r, sizeof(r));
    } else if (ch == SHTP_CH_CONTROL && n >= 8 && c[0] == SH2_FRS_WRITE_DATA) {
        uint8_t off = c[2];
        uint8_t status = 6; /* not in write mode */
        if (h->writing && off == h->w_got) {
            for (uint8_t i = 0; i < 2 && off + i < h->w_len; i++) {
                const uint8_t *w = c + 4 + 4 * i;
                h->w_buf[off + i] = (uint32_t)w[0] | (uint32_t)w[1] << 8 | (uint32_t)w[2] << 16 | (uint32_t)w[3] << 24;
                h->w_got++;
            }
            status = h->w_got >= h->w_len ? 3 : 0;
            if (status == 3 && h->write_valid_after) {
                uint8_t r0[4] = {SH2_FRS_WRITE_RESPONSE, 0, off, 0};
                push(h, SHTP_CH_CONTROL, r0, sizeof(r0));
                status = 8;
            }
            if (status == 3 || status == 8) {
                memcpy(h->user, h->w_buf, sizeof(h->user));
                h->user_len = h->w_len;
                h->writing = false;
                h->frs_writes++;
            }
        }
        uint8_t r[4] = {SH2_FRS_WRITE_RESPONSE, status, off, 0};
        push(h, SHTP_CH_CONTROL, r, sizeof(r));
    } else if (ch == SHTP_CH_CONTROL && n >= 9 && c[0] == SH2_SET_FEATURE) {
        h->set_features++;
        h->last_feature = c[1];
        h->last_interval = (uint32_t)c[5] | (uint32_t)c[6] << 8 | (uint32_t)c[7] << 16 | (uint32_t)c[8] << 24;
        if (c[1] == SH2_GYRO_CAL) {
            h->stream = true;
            h->next_report = h->now + REPORT_MS;
        }
    }
}

/* ---- transport callbacks ---- */

static void io_cs(void *ctx, int level)
{
    hub_t *h = ctx;
    if (level == 0 && h->cs == 1) { /* transaction starts: the hub clocks out its next packet */
        memset(h->out, 0, sizeof(h->out));
        h->out_pos = 0;
        h->in_len = 0;
        if (h->qn > 0) {
            pkt_t p = h->q[0];
            memmove(h->q, h->q + 1, (size_t)(h->qn - 1) * sizeof(pkt_t));
            h->qn--;
            size_t total = SHTP_HEADER_LEN + p.len;
            h->out[0] = (uint8_t)total;
            h->out[1] = (uint8_t)(total >> 8);
            h->out[2] = p.ch;
            h->out[3] = h->seq[p.ch]++;
            memcpy(h->out + SHTP_HEADER_LEN, p.data, p.len);
        }
    } else if (level == 1 && h->cs == 0 && h->in_len >= SHTP_HEADER_LEN) { /* ends: host packet */
        shtp_header_t hdr;
        if (shtp_parse_header(h->in, &hdr) && hdr.length > SHTP_HEADER_LEN && h->in_len >= hdr.length) {
            host_packet(h, hdr.channel, h->in + SHTP_HEADER_LEN, hdr.length - SHTP_HEADER_LEN);
        }
    }
    if (level == 1 && h->cs == 0) {
        h->now++; /* a transaction takes time: the driver's time limits must still work when
                     H_INTN never goes high */
    }
    h->cs = level;
}

static void io_wake(void *ctx, int level)
{
    ((hub_t *)ctx)->wake = level;
}

static void io_rst(void *ctx, int level)
{
    hub_t *h = ctx;
    if (level == 0) {
        h->held = true;
        h->qn = 0;
        h->booted = h->booting = false;
    } else if (h->rst == 0) {
        h->held = false;
        start_boot(h, 4); /* external */
    }
    h->rst = level;
}

static bool io_wait_intn(void *ctx, uint32_t timeout_ms)
{
    hub_t *h = ctx;
    uint32_t end = h->now + timeout_ms;
    for (;;) {
        tick(h);
        if (intn(h)) {
            return true;
        }
        if (h->now >= end) {
            return false;
        }
        h->now++;
    }
}

static int io_xfer(void *ctx, const uint8_t *tx, uint8_t *rx, size_t len)
{
    hub_t *h = ctx;
    if (h->cs != 0 || h->out_pos + len > sizeof(h->out) || h->in_len + len > sizeof(h->in)) {
        return -1;
    }
    memcpy(h->in + h->in_len, tx, len);
    h->in_len += len;
    memcpy(rx, h->out + h->out_pos, len);
    h->out_pos += len;
    return 0;
}

static void io_delay_us(void *ctx, uint32_t us)
{
    (void)ctx;
    (void)us;
}

static void io_delay_ms(void *ctx, uint32_t ms)
{
    hub_t *h = ctx;
    for (uint32_t i = 0; i < ms; i++) {
        h->now++;
        tick(h);
    }
}

static uint32_t io_now_ms(void *ctx)
{
    return ((hub_t *)ctx)->now;
}

static uint8_t txbuf[BNOC_XFER_MAX], rxbuf[BNOC_XFER_MAX];

/* A hub that booted at power-up; its boot messages are still unread (the ESP32 starts later). */
static void hub_init(hub_t *h)
{
    memset(h, 0, sizeof(*h));
    h->cs = h->wake = h->rst = 1;
    h->booted = true;
    h->cause = 1; /* power-on */
    h->generation = 1;
    h->strap_ok = true;
    h->id_request_generation = -1;
    boot_messages(h);
}

static bnoc_t driver(hub_t *h, bool with_rst)
{
    bnoc_t b = {
        .io = {.ctx = h, .cs = io_cs, .wake = io_wake, .rst = with_rst ? io_rst : NULL, .wait_intn = io_wait_intn,
               .xfer = io_xfer, .delay_us = io_delay_us, .delay_ms = io_delay_ms, .now_ms = io_now_ms},
        .txbuf = txbuf,
        .rxbuf = rxbuf,
    };
    return b;
}

/* ---- tests ---- */

static void test_soft_reset_with_stale_messages(void)
{
    hub_t h;
    hub_init(&h);
    bnoc_t b = driver(&h, false);
    bno08x_product_id_t id;
    memset(&id, 0, sizeof(id));
    CHECK(bnoc_reset(&b, &id) == BNOC_OK);
    CHECK(h.reset_cmds == 1);
    /* The product ID was requested after the commanded reset, not on the stale
     * "reset complete" from power-up. */
    CHECK(h.generation == 2 && h.id_request_generation == 2);
    CHECK(id.reset_cause == 2 && id.sw_major == 3 && id.sw_minor == 2 && id.sw_part == 0x12345678u);
    CHECK(h.strap_ok);           /* PS0/WAKE high when the hub rebooted */
    CHECK(h.cs == 1 && h.wake == 1);
}

static void test_soft_reset_while_streaming(void)
{
    hub_t h;
    hub_init(&h);
    h.qn = 0;
    h.stream = true; /* reports every 10 ms: the drain never sees a quiet line */
    bnoc_t b = driver(&h, false);
    bno08x_product_id_t id;
    CHECK(bnoc_reset(&b, &id) == BNOC_OK);
    CHECK(h.reset_cmds == 1 && h.id_request_generation == 2 && id.reset_cause == 2);
}

static void test_standby_and_wake(void)
{
    hub_t h;
    hub_init(&h);
    bnoc_t b = driver(&h, false);
    bno08x_product_id_t id;
    CHECK(bnoc_reset(&b, &id) == BNOC_OK);
    CHECK(bnoc_enable_report(&b, SH2_GYRO_CAL, 10000) == BNOC_OK);
    CHECK(h.set_features == 1 && h.last_feature == SH2_GYRO_CAL && h.last_interval == 10000);
    CHECK(bnoc_standby(&b) == BNOC_OK);
    CHECK(h.sleep_cmds == 1 && h.asleep);
    /* Next session: WAKE wakes the sleeping hub for the reset command. */
    CHECK(bnoc_reset(&b, &id) == BNOC_OK);
    CHECK(h.reset_cmds == 2 && h.generation == 3 && h.id_request_generation == 3 && !h.asleep);
}

static void test_hardware_reset_line(void)
{
    hub_t h;
    hub_init(&h);
    bnoc_t b = driver(&h, true);
    bno08x_product_id_t id;
    CHECK(bnoc_reset(&b, &id) == BNOC_OK);
    CHECK(h.reset_cmds == 0);            /* NRST pulse, no command */
    CHECK(id.reset_cause == 4 && h.id_request_generation == h.generation);
    CHECK(bnoc_standby(&b) == BNOC_OK);
    CHECK(h.held && h.rst == 0 && h.sleep_cmds == 0);
}

static void test_dead_sensor(void)
{
    hub_t h;
    hub_init(&h);
    h.dead = true;
    bnoc_t b = driver(&h, false);
    bno08x_product_id_t id;
    uint32_t start = h.now;
    CHECK(bnoc_reset(&b, &id) == BNOC_TIMEOUT);
    CHECK(h.now - start < 2000); /* gives up in bounded time */
    CHECK(h.wake == 1 && h.cs == 1);
}

static void test_reset_complete_never_comes(void)
{
    hub_t h;
    hub_init(&h);
    bnoc_t b = driver(&h, false);
    bno08x_product_id_t id;
    CHECK(bnoc_reset(&b, &id) == BNOC_OK);
    /* The hub accepts the reset command, then hangs during boot. */
    h.reset_pending = false;
    h.qn = 0;
    CHECK(bnoc_standby(&b) == BNOC_OK);
    h.booted = false; /* no H_INTN any more, not even for WAKE */
    CHECK(bnoc_reset(&b, &id) == BNOC_TIMEOUT);
}

static void test_frs_read(void)
{
    hub_t h;
    hub_init(&h);
    bnoc_t b = driver(&h, false);
    uint32_t w[4] = {0};
    size_t n = 99;
    /* a factory part with an empty serial record */
    CHECK(bnoc_frs_read(&b, SH2_FRS_SERIAL_NUMBER, w, 4, &n) == BNOC_OK && n == 0);
    h.serial = 0xC0FFEE42u;
    CHECK(bnoc_frs_read(&b, SH2_FRS_SERIAL_NUMBER, w, 4, &n) == BNOC_OK && n == 1 && w[0] == 0xC0FFEE42u);
    /* three words in two responses */
    h.user[0] = 1, h.user[1] = 2, h.user[2] = 0xA5A5A5A5u, h.user_len = 3;
    memset(w, 0, sizeof(w));
    CHECK(bnoc_frs_read(&b, SH2_FRS_USER_RECORD, w, 4, &n) == BNOC_OK && n == 3 && w[0] == 1 && w[1] == 2 &&
          w[2] == 0xA5A5A5A5u);
    /* truncated to the buffer */
    memset(w, 0, sizeof(w));
    CHECK(bnoc_frs_read(&b, SH2_FRS_USER_RECORD, w, 2, &n) == BNOC_OK && n == 2 && w[2] == 0);
    CHECK(bnoc_frs_read(&b, 0x1234, w, 4, &n) == BNOC_BAD_RESPONSE);
    CHECK(h.frs_reads == 5);
    h.dead = true;
    CHECK(bnoc_frs_read(&b, SH2_FRS_SERIAL_NUMBER, w, 4, &n) != BNOC_OK);
}

static void test_frs_write(void)
{
    hub_t h;
    hub_init(&h);
    bnoc_t b = driver(&h, false);
    const uint32_t label[4] = {0x11223344u, 0x55667788u, 0x99AABBCCu, 0xDDEEFF00u};
    CHECK(bnoc_frs_write(&b, SH2_FRS_USER_RECORD, label, 4) == BNOC_OK);
    CHECK(h.frs_writes == 1 && h.user_len == 4 && h.user[3] == 0xDDEEFF00u);
    uint32_t w[4] = {0};
    size_t n = 0;
    CHECK(bnoc_frs_read(&b, SH2_FRS_USER_RECORD, w, 4, &n) == BNOC_OK && n == 4 && memcmp(w, label, sizeof(w)) == 0);
    /* an odd number of words: the last data packet carries one word */
    CHECK(bnoc_frs_write(&b, SH2_FRS_USER_RECORD, label, 3) == BNOC_OK && h.user_len == 3 && h.user[2] == 0x99AABBCCu);
    /* the completion reported as "received", then "record valid" */
    h.write_valid_after = true;
    CHECK(bnoc_frs_write(&b, SH2_FRS_USER_RECORD, label, 4) == BNOC_OK && b.last_frs_status == 8);
    h.write_valid_after = false;
    /* refusals */
    h.write_refused = true;
    CHECK(bnoc_frs_write(&b, SH2_FRS_USER_RECORD, label, 4) == BNOC_BAD_RESPONSE && b.last_frs_status == 11);
    h.write_refused = false;
    CHECK(bnoc_frs_write(&b, SH2_FRS_SERIAL_NUMBER, label, 1) == BNOC_BAD_RESPONSE);
    CHECK(bnoc_frs_write(&b, SH2_FRS_USER_RECORD, label, 0) == BNOC_TOO_LARGE);
    h.dead = true;
    CHECK(bnoc_frs_write(&b, SH2_FRS_USER_RECORD, label, 4) != BNOC_OK);
}

int main(void)
{
    test_soft_reset_with_stale_messages();
    test_soft_reset_while_streaming();
    test_standby_and_wake();
    test_hardware_reset_line();
    test_dead_sensor();
    test_reset_complete_never_comes();
    test_frs_read();
    test_frs_write();
    printf("bno08x driver: %d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
