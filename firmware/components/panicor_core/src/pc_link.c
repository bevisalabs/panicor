#include "pc_link.h"

#include <string.h>

enum { S_MAGIC0, S_MAGIC1, S_KIND, S_LEN0, S_LEN1, S_PAYLOAD };

static int kind_valid(uint8_t k)
{
    return k >= PC_KIND_HELLO && k <= PC_KIND_PROV_RSP;
}

void pc_link_rx_init(pc_link_rx_t *rx)
{
    memset(rx, 0, sizeof(*rx));
}

static void resync(pc_link_rx_t *rx, uint8_t byte)
{
    rx->errors++;
    /* The offending byte may itself start a new frame. */
    rx->state = (byte == 'P') ? S_MAGIC1 : S_MAGIC0;
}

int pc_link_rx_byte(pc_link_rx_t *rx, pc_frame_t *out, uint8_t byte)
{
    switch (rx->state) {
    case S_MAGIC0:
        if (byte == 'P') {
            rx->state = S_MAGIC1;
        }
        return 0;
    case S_MAGIC1:
        if (byte == 'K') {
            rx->state = S_KIND;
        } else {
            resync(rx, byte);
        }
        return 0;
    case S_KIND:
        if (!kind_valid(byte)) {
            resync(rx, byte);
            return 0;
        }
        out->kind = byte;
        rx->state = S_LEN0;
        return 0;
    case S_LEN0:
        out->len = byte;
        rx->state = S_LEN1;
        return 0;
    case S_LEN1:
        out->len = (uint16_t)(out->len | (byte << 8));
        if (out->len > PC_LINK_MAX_PAYLOAD) {
            resync(rx, byte);
            return 0;
        }
        rx->have = 0;
        if (out->len == 0) {
            rx->state = S_MAGIC0;
            return 1;
        }
        rx->state = S_PAYLOAD;
        return 0;
    case S_PAYLOAD:
        out->payload[rx->have++] = byte;
        if (rx->have == out->len) {
            rx->state = S_MAGIC0;
            return 1;
        }
        return 0;
    default:
        rx->state = S_MAGIC0;
        return 0;
    }
}

size_t pc_link_encode(uint8_t kind, const uint8_t *payload, size_t len, uint8_t *out, size_t cap)
{
    if (len > PC_LINK_MAX_PAYLOAD || cap < PC_LINK_HEADER_LEN + len) {
        return 0;
    }
    out[0] = 'P';
    out[1] = 'K';
    out[2] = kind;
    out[3] = (uint8_t)(len & 0xff);
    out[4] = (uint8_t)(len >> 8);
    if (len) {
        memcpy(out + PC_LINK_HEADER_LEN, payload, len);
    }
    return PC_LINK_HEADER_LEN + len;
}

uint8_t pc_hello_check(uint8_t version, uint8_t mode, uint8_t *ack_version)
{
    if (mode == PC_MODE_UPDATE) {
        *ack_version = PC_UPDATE_PROTOCOL_VERSION;
        return version == PC_UPDATE_PROTOCOL_VERSION ? PC_ACK_OK : PC_ACK_UNSUPPORTED_VERSION;
    }
    *ack_version = PC_PROTOCOL_VERSION;
    if (mode != PC_MODE_SESSION && mode != PC_MODE_PROVISION) {
        return PC_ACK_UNSUPPORTED_MODE;
    }
    return version == PC_PROTOCOL_VERSION ? PC_ACK_OK : PC_ACK_UNSUPPORTED_VERSION;
}
