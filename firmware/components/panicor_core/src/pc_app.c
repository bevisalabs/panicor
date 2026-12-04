#include "pc_app.h"
#include "pc_link.h"

#include <string.h>

static void w16(uint8_t *b, uint16_t v)
{
    b[0] = (uint8_t)v;
    b[1] = (uint8_t)(v >> 8);
}

static void w32(uint8_t *b, uint32_t v)
{
    b[0] = (uint8_t)v;
    b[1] = (uint8_t)(v >> 8);
    b[2] = (uint8_t)(v >> 16);
    b[3] = (uint8_t)(v >> 24);
}

static uint16_t r16(const uint8_t *b)
{
    return (uint16_t)(b[0] | (b[1] << 8));
}

static uint32_t r32(const uint8_t *b)
{
    return (uint32_t)b[0] | ((uint32_t)b[1] << 8) | ((uint32_t)b[2] << 16) | ((uint32_t)b[3] << 24);
}

static bool in_range(uint32_t v, uint32_t lo, uint32_t hi)
{
    return v >= lo && v <= hi;
}

bool pc_config_valid(const pc_config_t *c)
{
    if (!in_range(c->frame_rate_hz, 1, 200)) {
        return false;
    }
    if (!in_range(c->sensor_rate_hz, 10, 400) || c->sensor_rate_hz < c->frame_rate_hz) {
        return false;
    }
    if (c->gyro_mrad_s > 35000 || c->accel_mm_s2 > 160000 || c->tilt_mdeg > 180000 ||
        c->orientation_mdeg > 180000 || c->mag_delta_cut > 50000) {
        return false;
    }
    if (!c->gyro_mrad_s && !c->accel_mm_s2 && !c->tilt_mdeg && !c->orientation_mdeg && !c->mag_delta_cut) {
        return false;
    }
    return in_range(c->debounce_samples, 1, 1000) && in_range(c->baseline_samples, 1, 1000) &&
           in_range(c->sensor_timeout_ms, 10, 10000) && (c->inputs & ~(uint32_t)PC_INPUT_ALL) == 0;
}

void pc_config_encode(const pc_config_t *c, uint8_t b[PC_CONFIG_LEN])
{
    w16(b + 0, c->frame_rate_hz);
    w16(b + 2, c->sensor_rate_hz);
    w32(b + 4, c->gyro_mrad_s);
    w32(b + 8, c->accel_mm_s2);
    w32(b + 12, c->tilt_mdeg);
    w32(b + 16, c->orientation_mdeg);
    w16(b + 20, c->debounce_samples);
    w16(b + 22, c->baseline_samples);
    w32(b + 24, c->sensor_timeout_ms);
    w32(b + 28, c->mag_delta_cut);
    memcpy(b + 32, c->nonce, PC_NONCE_LEN);
    w32(b + 48, c->inputs);
    memcpy(b + 52, c->sensor_label, PC_LABEL_LEN);
}

void pc_config_decode(const uint8_t b[PC_CONFIG_LEN], pc_config_t *c)
{
    c->frame_rate_hz = r16(b + 0);
    c->sensor_rate_hz = r16(b + 2);
    c->gyro_mrad_s = r32(b + 4);
    c->accel_mm_s2 = r32(b + 8);
    c->tilt_mdeg = r32(b + 12);
    c->orientation_mdeg = r32(b + 16);
    c->debounce_samples = r16(b + 20);
    c->baseline_samples = r16(b + 22);
    c->sensor_timeout_ms = r32(b + 24);
    c->mag_delta_cut = r32(b + 28);
    memcpy(c->nonce, b + 32, PC_NONCE_LEN);
    c->inputs = r32(b + 48);
    memcpy(c->sensor_label, b + 52, PC_LABEL_LEN);
}

void pc_status_encode(const pc_status_t *s, uint8_t b[PC_STATUS_LEN])
{
    b[0] = s->result;
    memcpy(b + 1, s->firmware, 3);
    memcpy(b + 4, s->config_echo, PC_CONFIG_LEN);
    uint8_t *o = b + 4 + PC_CONFIG_LEN;
    w32(o + 0, s->boot_count);
    w32(o + 4, s->session_count);
    w32(o + 8, s->tamper_count);
    w16(o + 12, s->flags);
    w16(o + 14, 0);
    memcpy(o + 16, s->chain_before, PC_CHAIN_LEN);
    for (int i = 0; i < PC_RECENT_BOOTS; i++) {
        w32(o + 16 + PC_CHAIN_LEN + 4 * i, s->recent_boots[i]);
    }
    memcpy(o + 16 + PC_CHAIN_LEN + 4 * PC_RECENT_BOOTS, s->sensor_label, PC_LABEL_LEN);
}

void pc_telemetry_encode(const pc_telemetry_t *t, uint8_t b[PC_TELEMETRY_LEN])
{
    w32(b + 0, t->seq);
    w32(b + 4, t->uptime_ms);
    b[8] = t->state;
    b[9] = 0;
    w16(b + 10, t->reasons);
    w16(b + 12, t->samples);
    w16(b + 14, 0);
    w32(b + 16, t->gyro_max_mrad_s);
    w32(b + 20, t->accel_max_mm_s2);
    w32(b + 24, t->tilt_max_mdeg);
    w32(b + 28, t->orientation_max_mdeg);
    w32(b + 32, t->mag_delta_max_cut);
    for (int i = 0; i < 3; i++) {
        w32(b + 36 + 4 * i, (uint32_t)t->gyro_mrad_s[i]);
        w32(b + 48 + 4 * i, (uint32_t)t->accel_mm_s2[i]);
        w32(b + 60 + 4 * i, (uint32_t)t->mag_cut[i]);
    }
    for (int i = 0; i < 4; i++) {
        w16(b + 72 + 2 * i, (uint16_t)t->rotation_q14[i]);
    }
}

void pc_telemetry_decode(const uint8_t b[PC_TELEMETRY_LEN], pc_telemetry_t *t)
{
    t->seq = r32(b + 0);
    t->uptime_ms = r32(b + 4);
    t->state = b[8];
    t->reasons = r16(b + 10);
    t->samples = r16(b + 12);
    t->gyro_max_mrad_s = r32(b + 16);
    t->accel_max_mm_s2 = r32(b + 20);
    t->tilt_max_mdeg = r32(b + 24);
    t->orientation_max_mdeg = r32(b + 28);
    t->mag_delta_max_cut = r32(b + 32);
    for (int i = 0; i < 3; i++) {
        t->gyro_mrad_s[i] = (int32_t)r32(b + 36 + 4 * i);
        t->accel_mm_s2[i] = (int32_t)r32(b + 48 + 4 * i);
        t->mag_cut[i] = (int32_t)r32(b + 60 + 4 * i);
    }
    for (int i = 0; i < 4; i++) {
        t->rotation_q14[i] = (int16_t)r16(b + 72 + 2 * i);
    }
}

size_t pc_msg_status(const pc_status_t *s, uint8_t out[2 + PC_STATUS_LEN])
{
    out[0] = PC_MSG_STATUS;
    out[1] = PC_STATUS_LEN;
    pc_status_encode(s, out + 2);
    return 2 + PC_STATUS_LEN;
}

size_t pc_msg_telemetry(const pc_telemetry_t *t, uint8_t out[2 + PC_TELEMETRY_LEN])
{
    out[0] = PC_MSG_TELEMETRY;
    out[1] = PC_TELEMETRY_LEN;
    pc_telemetry_encode(t, out + 2);
    return 2 + PC_TELEMETRY_LEN;
}

size_t pc_msg_response(const uint8_t *sig, size_t sig_len, uint8_t out[2 + PC_RESPONSE_LEN])
{
    if (sig_len == 0 || sig_len > PC_SIG_MAX) {
        return 0;
    }
    out[0] = PC_MSG_RESPONSE;
    out[1] = PC_RESPONSE_LEN;
    out[2] = (uint8_t)sig_len;
    memcpy(out + 3, sig, sig_len);
    memset(out + 3 + sig_len, 0, PC_SIG_MAX - sig_len);
    return 2 + PC_RESPONSE_LEN;
}

size_t pc_msg_update_ack(uint8_t stage, uint8_t status, uint32_t offset, uint8_t out[2 + PC_UPDATE_ACK_LEN])
{
    out[0] = PC_MSG_UPDATE_ACK;
    out[1] = PC_UPDATE_ACK_LEN;
    out[2] = stage;
    out[3] = status;
    out[4] = 0;
    out[5] = 0;
    w32(out + 6, offset);
    return 2 + PC_UPDATE_ACK_LEN;
}

size_t pc_msg_update_state(const pc_update_state_t *s, uint8_t out[2 + PC_UPDATE_STATE_LEN])
{
    uint8_t *b = out + 2;
    memset(out, 0, 2 + PC_UPDATE_STATE_LEN);
    out[0] = PC_MSG_UPDATE_STATE;
    out[1] = PC_UPDATE_STATE_LEN;
    w32(b, PC_UPDATE_PROTOCOL_VERSION);
    memcpy(b + 4, s->version, 31); /* keep a terminating NUL */
    memcpy(b + 36, s->project, 31);
    w32(b + 68, s->app_secure_version);
    w32(b + 72, s->efuse_secure_version);
    w32(b + 76, s->bootloader_version);
    b[80] = s->pending ? 1 : 0;
    b[81] = s->self_check_ok ? 1 : 0;
    b[82] = (uint8_t)s->flags;
    b[83] = (uint8_t)(s->flags >> 8);
    w32(b + 84, s->boot_count);
    w32(b + 88, s->session_count);
    w32(b + 92, s->tamper_count);
    memcpy(b + 96, s->chain, 32);
    return 2 + PC_UPDATE_STATE_LEN;
}

size_t pc_msg_log(const pc_log_t *l, uint8_t out[2 + PC_LOG_LEN])
{
    uint8_t *b = out + 2;
    memset(out, 0, 2 + PC_LOG_LEN);
    size_t n = l->len > PC_LOG_TEXT ? PC_LOG_TEXT : l->len;
    out[0] = PC_MSG_LOG;
    out[1] = PC_LOG_LEN;
    w32(b, l->seq);
    b[4] = (uint8_t)l->dropped;
    b[5] = (uint8_t)(l->dropped >> 8);
    b[6] = l->level;
    b[7] = (uint8_t)n;
    memcpy(b + 8, l->text, n);
    return 2 + PC_LOG_LEN;
}

size_t pc_msg_attest_data(uint8_t status, uint16_t total, uint16_t offset, const uint8_t *data, size_t len,
                          uint8_t out[2 + PC_ATTEST_DATA_LEN])
{
    if (len > PC_ATTEST_CHUNK || (len > 0 && data == NULL)) {
        return 0;
    }
    uint8_t *b = out + 2;
    memset(out, 0, 2 + PC_ATTEST_DATA_LEN);
    out[0] = PC_MSG_ATTEST_DATA;
    out[1] = PC_ATTEST_DATA_LEN;
    b[0] = status;
    b[1] = (uint8_t)len;
    w16(b + 2, total);
    w16(b + 4, offset);
    if (len > 0) {
        memcpy(b + 8, data, len);
    }
    return 2 + PC_ATTEST_DATA_LEN;
}

static size_t host_msg_len(uint8_t type)
{
    switch (type) {
    case PC_MSG_ATTEST_REQUEST:
        return PC_ATTEST_REQUEST_LEN;
    case PC_MSG_CONFIG:
        return PC_CONFIG_LEN;
    case PC_MSG_CHALLENGE:
        return PC_CHALLENGE_LEN;
    case PC_MSG_UPDATE_BEGIN:
    case PC_MSG_UPDATE_BEGIN_BOOTLOADER:
    case PC_MSG_UPDATE_BEGIN_TEE:
        return PC_UPDATE_BEGIN_LEN;
    case PC_MSG_UPDATE_DATA:
        return PC_UPDATE_DATA_LEN;
    case PC_MSG_UPDATE_END:
        return PC_UPDATE_END_LEN;
    case PC_MSG_UPDATE_QUERY:
        return PC_UPDATE_QUERY_LEN;
    case PC_MSG_UPDATE_CONFIRM:
        return PC_UPDATE_CONFIRM_LEN;
    default:
        return 0;
    }
}

static bool all_zero(const uint8_t *p, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        if (p[i] != 0) {
            return false;
        }
    }
    return true;
}

/* One complete host message (type, len checked): decode it, strict about padding. */
static pc_msg_rx_result_t decode_host(const uint8_t *m, pc_host_msg_t *out)
{
    const uint8_t *b = m + 2;
    switch (m[0]) {
    case PC_MSG_CONFIG:
        pc_config_decode(b, &out->config);
        return PC_MSG_RX_CONFIG;
    case PC_MSG_CHALLENGE:
        memcpy(out->challenge, b, PC_CHALLENGE_LEN);
        return PC_MSG_RX_CHALLENGE;
    case PC_MSG_UPDATE_BEGIN:
    case PC_MSG_UPDATE_BEGIN_BOOTLOADER:
    case PC_MSG_UPDATE_BEGIN_TEE:
        out->begin.size = r32(b);
        out->begin.secure_version = r32(b + 4);
        memcpy(out->begin.sha256, b + 8, 32);
        return m[0] == PC_MSG_UPDATE_BEGIN            ? PC_MSG_RX_UPDATE_BEGIN
               : m[0] == PC_MSG_UPDATE_BEGIN_TEE      ? PC_MSG_RX_UPDATE_BEGIN_TEE
                                                      : PC_MSG_RX_UPDATE_BEGIN_BOOTLOADER;
    case PC_MSG_UPDATE_DATA: {
        uint16_t n = r16(b + 4);
        if (n == 0 || n > PC_UPDATE_CHUNK || b[6] != 0 || b[7] != 0 || !all_zero(b + 8 + n, PC_UPDATE_CHUNK - n)) {
            return PC_MSG_RX_ERROR;
        }
        out->data.offset = r32(b);
        out->data.len = n;
        memcpy(out->data.data, b + 8, n);
        return PC_MSG_RX_UPDATE_DATA;
    }
    case PC_MSG_UPDATE_END:
        return all_zero(b, PC_UPDATE_END_LEN) ? PC_MSG_RX_UPDATE_END : PC_MSG_RX_ERROR;
    case PC_MSG_UPDATE_QUERY:
        return all_zero(b, PC_UPDATE_QUERY_LEN) ? PC_MSG_RX_UPDATE_QUERY : PC_MSG_RX_ERROR;
    case PC_MSG_UPDATE_CONFIRM:
        return all_zero(b, PC_UPDATE_CONFIRM_LEN) ? PC_MSG_RX_UPDATE_CONFIRM : PC_MSG_RX_ERROR;
    case PC_MSG_ATTEST_REQUEST:
        if (b[34] != 0 || b[35] != 0) {
            return PC_MSG_RX_ERROR;
        }
        memcpy(out->attest.nonce, b, PC_ATTEST_NONCE_LEN);
        out->attest.offset = r16(b + 32);
        return PC_MSG_RX_ATTEST_REQUEST;
    default:
        return PC_MSG_RX_ERROR;
    }
}

void pc_msg_rx_init(pc_msg_rx_t *rx)
{
    rx->have = 0;
}

pc_msg_rx_result_t pc_msg_rx_push(pc_msg_rx_t *rx, const uint8_t *data, size_t len, size_t *consumed,
                                  pc_host_msg_t *out)
{
    size_t i = 0;
    *consumed = 0;
    while (i < len) {
        rx->buf[rx->have++] = data[i++];
        size_t want = host_msg_len(rx->buf[0]);
        if (rx->have == 1 && want == 0) {
            return PC_MSG_RX_ERROR;
        }
        if (rx->have == 2 && rx->buf[1] != want) {
            return PC_MSG_RX_ERROR;
        }
        if (rx->have == 2 + want) {
            pc_msg_rx_result_t res = decode_host(rx->buf, out);
            rx->have = 0;
            *consumed = i;
            return res;
        }
    }
    *consumed = i;
    return PC_MSG_RX_MORE;
}
