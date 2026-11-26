#include "bno08x_proto.h"

#include <string.h>

bool shtp_parse_header(const uint8_t h[SHTP_HEADER_LEN], shtp_header_t *out)
{
    uint16_t raw = (uint16_t)(h[0] | (h[1] << 8));
    if (raw == 0xFFFF) {
        return false;
    }
    out->continuation = (raw & 0x8000) != 0;
    out->length = raw & 0x7FFF;
    out->channel = h[2];
    out->seq = h[3];
    return true;
}

size_t shtp_build(uint8_t channel, uint8_t seq, const uint8_t *cargo, size_t cargo_len, uint8_t *out, size_t cap)
{
    size_t total = SHTP_HEADER_LEN + cargo_len;
    if (total > cap || total > 0x7FFF) {
        return 0;
    }
    out[0] = (uint8_t)(total & 0xFF);
    out[1] = (uint8_t)(total >> 8);
    out[2] = channel;
    out[3] = seq;
    memcpy(out + SHTP_HEADER_LEN, cargo, cargo_len);
    return total;
}

void sh2_set_feature(uint8_t report_id, uint32_t interval_us, uint8_t b[17])
{
    memset(b, 0, 17);
    b[0] = SH2_SET_FEATURE;
    b[1] = report_id;
    b[5] = (uint8_t)interval_us;
    b[6] = (uint8_t)(interval_us >> 8);
    b[7] = (uint8_t)(interval_us >> 16);
    b[8] = (uint8_t)(interval_us >> 24);
}

/* Input report lengths in bytes, including the 4-byte common prefix. */
static int report_len(uint8_t id)
{
    switch (id) {
    case SH2_GYRO_CAL:
    case SH2_MAG_CAL:
    case SH2_LINEAR_ACCEL:
    case SH2_GRAVITY:
        return 10;
    case SH2_ROTATION_VECTOR:
        return 14;
    case SH2_GAME_ROTATION_VECTOR:
        return 12;
    case SH2_MAG_UNCAL: /* x, y, z uncalibrated + x, y, z hard-iron bias, Q4 (VERIFY) */
        return 16;
    case SH2_BASE_TIMESTAMP:
    case SH2_TIMESTAMP_REBASE:
        return 5;
    default:
        return -1;
    }
}

static float q(const uint8_t *p, int qpoint)
{
    int16_t v = (int16_t)(p[0] | (p[1] << 8));
    return (float)v / (float)(1 << qpoint);
}

static void vec3(const uint8_t *p, int qpoint, float out[3])
{
    for (int i = 0; i < 3; i++) {
        out[i] = q(p + 2 * i, qpoint);
    }
}

int sh2_parse_input_reports(const uint8_t *c, size_t len, sh2_values_t *v, sh2_report_cb cb, void *ctx)
{
    size_t off = 0;
    int n = 0;
    while (off < len) {
        uint8_t id = c[off];
        int rl = report_len(id);
        if (rl < 0 || off + (size_t)rl > len) {
            return -1;
        }
        const uint8_t *r = c + off;
        const uint8_t *data = r + 4; /* after report id, sequence, status, delay */
        switch (id) {
        case SH2_GYRO_CAL:
            vec3(data, 9, v->gyro);
            break;
        case SH2_MAG_CAL:
            vec3(data, 4, v->mag);
            break;
        case SH2_MAG_UNCAL:
            vec3(data, 4, v->mag_raw); /* the bias estimate (bytes 10..15) is not used */
            break;
        case SH2_LINEAR_ACCEL:
            vec3(data, 8, v->lin_accel);
            break;
        case SH2_GRAVITY:
            vec3(data, 8, v->gravity);
            break;
        case SH2_ROTATION_VECTOR:
            for (int i = 0; i < 4; i++) {
                v->quat[i] = q(data + 2 * i, 14);
            }
            v->accuracy_quat = r[2] & 0x03;
            break;
        default:
            break; /* timestamp records and game rotation vector are not used */
        }
        if (id != SH2_BASE_TIMESTAMP && id != SH2_TIMESTAMP_REBASE) {
            n++;
            if (cb) {
                cb(ctx, id, v);
            }
        }
        off += (size_t)rl;
    }
    return n;
}
