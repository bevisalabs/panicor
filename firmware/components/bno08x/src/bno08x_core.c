#include "bno08x_core.h"

#include <string.h>

#define RESET_PULSE_MS 10
#define RESET_WAIT_MS 1500  /* first H_INTN after about 94 ms per datasheet */
#define PRODUCT_ID_WAIT_MS 500
#define SEND_WAIT_MS 200
#define DRAIN_QUIET_MS 20
#define DRAIN_MAX 64

/* One SHTP transaction: optionally sends `tx` (a full packet) while receiving. */
static int transfer(bnoc_t *b, const uint8_t *tx, size_t txlen, uint32_t timeout_ms, shtp_header_t *hdr,
                    uint8_t *cargo, size_t cap, size_t *cargo_len)
{
    const bnoc_io_t *io = &b->io;
    memset(hdr, 0, sizeof(*hdr));
    *cargo_len = 0;
    if (txlen) {
        io->wake(io->ctx, 0); /* request: the sensor asserts H_INTN when ready */
    }
    if (!io->wait_intn(io->ctx, timeout_ms)) {
        io->wake(io->ctx, 1);
        return BNOC_TIMEOUT;
    }
    memset(b->txbuf, 0, BNOC_XFER_MAX);
    if (txlen) {
        memcpy(b->txbuf, tx, txlen);
    }
    io->cs(io->ctx, 0);
    io->delay_us(io->ctx, 1);
    io->wake(io->ctx, 1);

    int err = io->xfer(io->ctx, b->txbuf, b->rxbuf, SHTP_HEADER_LEN) == 0 ? BNOC_OK : BNOC_IO;
    if (err == BNOC_OK && !shtp_parse_header(b->rxbuf, hdr)) {
        err = BNOC_BAD_RESPONSE;
    }
    if (err == BNOC_OK) {
        size_t rxlen = hdr->length >= SHTP_HEADER_LEN ? hdr->length : 0;
        size_t total = rxlen > txlen ? rxlen : txlen;
        /* SHTP allows reading a packet partially: the sensor resends the remainder as a
         * continuation, so capping at BNOC_XFER_MAX is safe. */
        if (total > BNOC_XFER_MAX) {
            total = BNOC_XFER_MAX;
        }
        if (total > SHTP_HEADER_LEN &&
            io->xfer(io->ctx, b->txbuf + SHTP_HEADER_LEN, b->rxbuf + SHTP_HEADER_LEN, total - SHTP_HEADER_LEN) != 0) {
            err = BNOC_IO;
        }
        if (err == BNOC_OK && rxlen > SHTP_HEADER_LEN) {
            size_t n = (rxlen < total ? rxlen : total) - SHTP_HEADER_LEN;
            if (n > cap) {
                n = cap;
            }
            memcpy(cargo, b->rxbuf + SHTP_HEADER_LEN, n);
            *cargo_len = n;
        }
    }
    io->cs(io->ctx, 1);
    return err;
}

int bnoc_read(bnoc_t *b, uint32_t timeout_ms, shtp_header_t *hdr, uint8_t *cargo, size_t cap, size_t *cargo_len)
{
    return transfer(b, NULL, 0, timeout_ms, hdr, cargo, cap, cargo_len);
}

static int send(bnoc_t *b, uint8_t channel, const uint8_t *cargo, size_t len)
{
    uint8_t pkt[SHTP_HEADER_LEN + 32];
    size_t n = shtp_build(channel, b->tx_seq[channel]++, cargo, len, pkt, sizeof(pkt));
    if (!n) {
        return BNOC_TOO_LARGE;
    }
    shtp_header_t hdr;
    uint8_t scratch[64];
    size_t got;
    /* Whatever arrives during the write is dropped (only used during setup). */
    return transfer(b, pkt, n, SEND_WAIT_MS, &hdr, scratch, sizeof(scratch), &got);
}

/* Read and drop pending packets until H_INTN stays high for DRAIN_QUIET_MS (at most
 * DRAIN_MAX packets): old messages, e.g. the "reset complete" from power-up, must not be
 * taken for the answer to a software reset. */
static void drain(bnoc_t *b)
{
    shtp_header_t hdr;
    uint8_t cargo[64];
    size_t len;
    for (int i = 0; i < DRAIN_MAX; i++) {
        if (bnoc_read(b, DRAIN_QUIET_MS, &hdr, cargo, sizeof(cargo), &len) == BNOC_TIMEOUT) {
            return;
        }
    }
}

static int exec_cmd(bnoc_t *b, uint8_t cmd)
{
    return send(b, SHTP_CH_EXECUTABLE, &cmd, 1);
}

int bnoc_standby(bnoc_t *b)
{
    if (b->io.rst) {
        b->io.rst(b->io.ctx, 0);
        return BNOC_OK;
    }
    drain(b);
    return exec_cmd(b, SHTP_EXEC_CMD_SLEEP);
}

static bool before(uint32_t now, uint32_t end)
{
    return (int32_t)(end - now) > 0;
}

int bnoc_reset(bnoc_t *b, bno08x_product_id_t *id)
{
    const bnoc_io_t *io = &b->io;
    io->wake(io->ctx, 1); /* PS0 high through the reset: SPI strap */
    if (io->rst) {
        memset(b->tx_seq, 0, sizeof(b->tx_seq));
        io->rst(io->ctx, 0);
        io->delay_ms(io->ctx, RESET_PULSE_MS);
        io->rst(io->ctx, 1);
    } else {
        drain(b);
        int err = exec_cmd(b, SHTP_EXEC_CMD_RESET);
        if (err != BNOC_OK) {
            return err;
        }
        memset(b->tx_seq, 0, sizeof(b->tx_seq));
    }

    /* Advertisement, reset complete (ch 1), unsolicited init (ch 2). */
    bool reset_seen = false;
    shtp_header_t hdr;
    uint8_t cargo[SHTP_MAX_CARGO];
    size_t len;
    uint32_t end = io->now_ms(io->ctx) + RESET_WAIT_MS;
    while (!reset_seen && before(io->now_ms(io->ctx), end)) {
        if (bnoc_read(b, 300, &hdr, cargo, sizeof(cargo), &len) != BNOC_OK) {
            continue;
        }
        if (hdr.channel == SHTP_CH_EXECUTABLE && len >= 1 && cargo[0] == SHTP_EXEC_RESET_COMPLETE) {
            reset_seen = true;
        }
    }
    if (!reset_seen) {
        return BNOC_TIMEOUT;
    }

    uint8_t req[2] = {SH2_PRODUCT_ID_REQUEST, 0};
    int err = send(b, SHTP_CH_CONTROL, req, sizeof(req));
    if (err != BNOC_OK) {
        return err;
    }
    end = io->now_ms(io->ctx) + PRODUCT_ID_WAIT_MS;
    while (before(io->now_ms(io->ctx), end)) {
        if (bnoc_read(b, 100, &hdr, cargo, sizeof(cargo), &len) != BNOC_OK) {
            continue;
        }
        if (hdr.channel == SHTP_CH_CONTROL && len >= 16 && cargo[0] == SH2_PRODUCT_ID_RESPONSE) {
            id->reset_cause = cargo[1];
            id->sw_major = cargo[2];
            id->sw_minor = cargo[3];
            id->sw_part = cargo[4] | (cargo[5] << 8) | (cargo[6] << 16) | ((uint32_t)cargo[7] << 24);
            id->sw_build = cargo[8] | (cargo[9] << 8) | (cargo[10] << 16) | ((uint32_t)cargo[11] << 24);
            id->sw_patch = (uint16_t)(cargo[12] | (cargo[13] << 8));
            return BNOC_OK;
        }
    }
    return BNOC_TIMEOUT;
}

int bnoc_enable_report(bnoc_t *b, uint8_t report_id, uint32_t interval_us)
{
    uint8_t cmd[17];
    sh2_set_feature(report_id, interval_us, cmd);
    return send(b, SHTP_CH_CONTROL, cmd, sizeof(cmd));
}

#define FRS_WAIT_MS 500

int bnoc_frs_read(bnoc_t *b, uint16_t type, uint32_t *words, size_t cap, size_t *n)
{
    const bnoc_io_t *io = &b->io;
    /* offset 0, block size 0 = the whole record */
    uint8_t req[8] = {SH2_FRS_READ_REQUEST, 0, 0, 0, (uint8_t)type, (uint8_t)(type >> 8), 0, 0};
    int err = send(b, SHTP_CH_CONTROL, req, sizeof(req));
    if (err != BNOC_OK) {
        return err;
    }
    *n = 0;
    shtp_header_t hdr;
    uint8_t cargo[SHTP_MAX_CARGO];
    size_t len;
    uint32_t end = io->now_ms(io->ctx) + FRS_WAIT_MS;
    while (before(io->now_ms(io->ctx), end)) {
        if (bnoc_read(b, 100, &hdr, cargo, sizeof(cargo), &len) != BNOC_OK) {
            continue;
        }
        if (hdr.channel != SHTP_CH_CONTROL || len < 16 || cargo[0] != SH2_FRS_READ_RESPONSE ||
            (cargo[12] | cargo[13] << 8) != type) {
            continue;
        }
        uint8_t status = cargo[1] & 0x0F;
        size_t count = cargo[1] >> 4; /* 0..2 data words in this response */
        size_t offset = (size_t)(cargo[2] | cargo[3] << 8);
        for (size_t i = 0; i < count && i < 2; i++) {
            const uint8_t *w = cargo + 4 + 4 * i;
            if (offset + i < cap) {
                words[offset + i] = w[0] | w[1] << 8 | w[2] << 16 | (uint32_t)w[3] << 24;
            }
            if (offset + i + 1 > *n && offset + i < cap) {
                *n = offset + i + 1;
            }
        }
        switch (status) {
        case 0: /* more to come */
            break;
        case 3: /* record completed */
        case 6: /* block completed (deprecated) */
        case 7: /* block and record completed (deprecated) */
            return BNOC_OK;
        case 5: /* record empty */
            *n = 0;
            return BNOC_OK;
        default: /* 1 unknown type, 2 busy, 4 offset out of range, 8 device error */
            return BNOC_BAD_RESPONSE;
        }
    }
    return BNOC_TIMEOUT;
}

/* The next FRS write response (status) within FRS_WAIT_MS; -1 on timeout. */
static int frs_write_status(bnoc_t *b)
{
    const bnoc_io_t *io = &b->io;
    shtp_header_t hdr;
    uint8_t cargo[SHTP_MAX_CARGO];
    size_t len;
    uint32_t end = io->now_ms(io->ctx) + FRS_WAIT_MS;
    while (before(io->now_ms(io->ctx), end)) {
        if (bnoc_read(b, 100, &hdr, cargo, sizeof(cargo), &len) != BNOC_OK) {
            continue;
        }
        if (hdr.channel == SHTP_CH_CONTROL && len >= 4 && cargo[0] == SH2_FRS_WRITE_RESPONSE) {
            return cargo[1];
        }
    }
    return -1;
}

/* FRS write response statuses (SH-2 6.3.4): 0 words received, 3 write completed, 4 ready for
 * data, 8 record valid; everything else ends the write with an error. */
static bool frs_write_failed(int st)
{
    return st != 0 && st != 3 && st != 4 && st != 8;
}

int bnoc_frs_write(bnoc_t *b, uint16_t type, const uint32_t *words, size_t n)
{
    if (n == 0 || n > 64) {
        return BNOC_TOO_LARGE;
    }
    b->last_frs_status = -1;
    uint8_t req[6] = {SH2_FRS_WRITE_REQUEST, 0, (uint8_t)n, 0, (uint8_t)type, (uint8_t)(type >> 8)};
    int err = send(b, SHTP_CH_CONTROL, req, sizeof(req));
    if (err != BNOC_OK) {
        return err;
    }
    int st = frs_write_status(b);
    b->last_frs_status = st;
    if (st != 4) { /* 4: ready for data */
        return st < 0 ? BNOC_TIMEOUT : BNOC_BAD_RESPONSE;
    }
    bool done = false;
    for (size_t off = 0; off < n; off += 2) {
        uint8_t d[12] = {SH2_FRS_WRITE_DATA, 0, (uint8_t)off, (uint8_t)(off >> 8)};
        for (size_t i = 0; i < 2 && off + i < n; i++) {
            uint32_t w = words[off + i];
            d[4 + 4 * i] = (uint8_t)w;
            d[5 + 4 * i] = (uint8_t)(w >> 8);
            d[6 + 4 * i] = (uint8_t)(w >> 16);
            d[7 + 4 * i] = (uint8_t)(w >> 24);
        }
        err = send(b, SHTP_CH_CONTROL, d, off + 1 < n ? 12 : 8);
        if (err != BNOC_OK) {
            return err;
        }
        st = frs_write_status(b);
        b->last_frs_status = st;
        if (st < 0) {
            return BNOC_TIMEOUT;
        }
        if (frs_write_failed(st)) {
            return BNOC_BAD_RESPONSE;
        }
        if (st == 3 || st == 8) {
            done = off + 2 >= n;
            if (!done) {
                return BNOC_BAD_RESPONSE; /* completed before all words were sent */
            }
        }
    }
    /* all words received: wait for "write completed" or "record valid" */
    while (!done) {
        st = frs_write_status(b);
        b->last_frs_status = st;
        if (st < 0) {
            return BNOC_TIMEOUT;
        }
        if (frs_write_failed(st)) {
            return BNOC_BAD_RESPONSE;
        }
        done = st == 3 || st == 8;
    }
    return BNOC_OK;
}
