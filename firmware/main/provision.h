/* Provisioning commands (docs/protocol.md section 3). */
#pragma once

#include <stddef.h>
#include <stdint.h>

enum {
    PROV_CMD_INFO = 0x01,
    PROV_CMD_GENKEY = 0x02,
    PROV_CMD_SET_CERT = 0x03,
    PROV_CMD_SET_CA = 0x04,
    PROV_CMD_SET_HOST_PIN = 0x05,
    PROV_CMD_COMMIT = 0x06,
    /* H2 only (until the ESP32-C5): the public key of a burnt eFuse key after an NVS erase,
     * adopted after a signature check (keystore.h ks_adopt_public_key). */
    PROV_CMD_SET_PUBKEY = 0x07,
};

enum {
    PROV_OK = 0,
    PROV_BAD_REQUEST = 1,
    PROV_WRONG_STATE = 2,
    PROV_INTERNAL = 3,
    PROV_LOCKED = 4,
    PROV_CONFIRM_REQUIRED = 5,
    PROV_PUBKEY_UNKNOWN = 6, /* GENKEY: key burnt, its public key not on the device: SET_PUBKEY */
};

/* GENKEY request flags (one byte). */
#define PROV_GENKEY_BURN_CONFIRMED 0x01u

enum { PROV_STATE_EMPTY = 0, PROV_STATE_KEY = 1, PROV_STATE_COMMITTED = 2 };

#define PROV_RSP_DATA_MAX 65

/* Handle one PROV_REQ payload (cmd + data). Writes the PROV_RSP payload (cmd, status, data)
 * into `rsp` and returns its length. */
size_t prov_handle(const uint8_t *req, size_t len, uint8_t rsp[2 + PROV_RSP_DATA_MAX]);
