/* Link layer framing (docs/protocol.md section 1). Portable C, no ESP-IDF dependencies. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define PC_PROTOCOL_VERSION 10
/* Update mode (docs/protocol.md "Update mode"): FROZEN since firmware 1.0. Every firmware
 * accepts HELLO(PC_UPDATE_PROTOCOL_VERSION, PC_MODE_UPDATE) whatever PC_PROTOCOL_VERSION is,
 * so an update can always be installed. Never change this number or the update messages. */
#define PC_UPDATE_PROTOCOL_VERSION 1
#define PC_LINK_HEADER_LEN 5
#define PC_LINK_MAX_PAYLOAD 1024

enum {
    PC_KIND_HELLO = 0x01,
    PC_KIND_HELLO_ACK = 0x02,
    PC_KIND_TLS = 0x03,
    PC_KIND_PROV_REQ = 0x04,
    PC_KIND_PROV_RSP = 0x05,
};

enum { PC_MODE_SESSION = 1, PC_MODE_PROVISION = 2, PC_MODE_UPDATE = 3 };

enum {
    PC_ACK_OK = 0,
    PC_ACK_UNSUPPORTED_VERSION = 1,
    PC_ACK_UNSUPPORTED_MODE = 2,
    PC_ACK_NOT_PROVISIONED = 3,
    PC_ACK_LOCKED = 4,
};

typedef struct {
    uint8_t kind;
    uint16_t len;
    uint8_t payload[PC_LINK_MAX_PAYLOAD];
} pc_frame_t;

/* Byte-wise receiver that resynchronises on the magic after any malformed header. */
typedef struct {
    uint8_t state;
    uint16_t have;
    uint32_t errors; /* malformed headers seen (diagnostics) */
} pc_link_rx_t;

void pc_link_rx_init(pc_link_rx_t *rx);

/* Feed one byte. Returns 1 when `out` holds a complete frame, 0 otherwise.
 * `out` is used as the assembly buffer and must stay the same between calls. */
int pc_link_rx_byte(pc_link_rx_t *rx, pc_frame_t *out, uint8_t byte);

/* Version check of a HELLO: PC_ACK_OK, PC_ACK_UNSUPPORTED_VERSION or PC_ACK_UNSUPPORTED_MODE.
 * *ack_version is the version the HELLO_ACK carries (the update protocol version in update
 * mode, the main protocol version otherwise). Mode-specific refusals (not provisioned,
 * locked) are the caller's. */
uint8_t pc_hello_check(uint8_t version, uint8_t mode, uint8_t *ack_version);

/* Encode a frame into `out`. Returns the encoded length, or 0 if it does not fit. */
size_t pc_link_encode(uint8_t kind, const uint8_t *payload, size_t len, uint8_t *out, size_t cap);

#ifdef __cplusplus
}
#endif
