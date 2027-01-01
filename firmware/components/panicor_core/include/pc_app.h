/* Application messages inside TLS (docs/protocol.md section 2). Portable C. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    PC_MSG_TELEMETRY = 0x01,
    PC_MSG_STATUS = 0x02,
    PC_MSG_RESPONSE = 0x03,
    PC_MSG_UPDATE_ACK = 0x04,
    PC_MSG_UPDATE_STATE = 0x05, /* update mode (frozen) */
    PC_MSG_LOG = 0x06,          /* session only (protocol v8, PLAN.md C31) */
    PC_MSG_ATTEST_DATA = 0x07,  /* session only (protocol v12, PLAN.md C46) */
    PC_MSG_CONFIG = 0x10,
    PC_MSG_CHALLENGE = 0x11,
    PC_MSG_UPDATE_BEGIN = 0x12,
    PC_MSG_UPDATE_DATA = 0x13,
    PC_MSG_UPDATE_END = 0x14,
    PC_MSG_UPDATE_QUERY = 0x15,   /* update mode (frozen) */
    PC_MSG_UPDATE_CONFIRM = 0x16, /* update mode (frozen) */
    PC_MSG_UPDATE_BEGIN_BOOTLOADER = 0x17, /* update mode (frozen): like UPDATE_BEGIN, the
                                            * version field is the bootloader version */
    PC_MSG_ATTEST_REQUEST = 0x18, /* session only (protocol v12, PLAN.md C46) */
    PC_MSG_UPDATE_BEGIN_TEE = 0x19, /* update mode (extension, PLAN.md C46): like UPDATE_BEGIN,
                                     * a TEE image follows */
};

#define PC_NONCE_LEN 16
#define PC_CHAIN_LEN 32
#define PC_RECENT_BOOTS 8
#define PC_CHALLENGE_LEN 32
#define PC_SIG_MAX 72 /* DER ECDSA P-256 */
#define PC_CONFIG_LEN 68
#define PC_LABEL_LEN 16
#define PC_STATUS_LEN (4 + PC_CONFIG_LEN + 16 + PC_CHAIN_LEN + 4 * PC_RECENT_BOOTS + PC_LABEL_LEN)
#define PC_TELEMETRY_LEN 80
#define PC_RESPONSE_LEN (1 + PC_SIG_MAX)
/* Firmware update (docs/protocol.md "Firmware update", PLAN.md C29) */
#define PC_UPDATE_CHUNK 240
#define PC_UPDATE_BEGIN_LEN 40
#define PC_UPDATE_DATA_LEN (8 + PC_UPDATE_CHUNK)
#define PC_UPDATE_END_LEN 4
#define PC_UPDATE_ACK_LEN 8
#define PC_UPDATE_QUERY_LEN 4
#define PC_UPDATE_CONFIRM_LEN 4
#define PC_UPDATE_STATE_LEN 128
#define PC_LOG_TEXT 128
#define PC_LOG_LEN (8 + PC_LOG_TEXT)
/* Attestation (PLAN.md C46): the host fetches the bundle
 * `u16 cert_len ‖ attestation certificate (DER) ‖ ESP-TEE token (JSON)` in chunks. */
#define PC_ATTEST_NONCE_LEN 32
#define PC_ATTEST_REQUEST_LEN 36 /* nonce 32, offset u16, reserved u16 (0) */
#define PC_ATTEST_CHUNK 200
#define PC_ATTEST_DATA_LEN (8 + PC_ATTEST_CHUNK)
#define PC_ATTEST_MAX 4096 /* largest bundle */
#define PC_MSG_MAX (2 + PC_UPDATE_DATA_LEN) /* largest host -> device message */

enum {
    PC_ATTEST_OK = 0,
    PC_ATTEST_UNSUPPORTED = 1, /* firmware without ESP-TEE */
    PC_ATTEST_FAILED = 2,      /* token or certificate could not be produced */
    PC_ATTEST_BAD_OFFSET = 3,  /* offset beyond the bundle */
};

enum { PC_UPDATE_STAGE_BEGIN = 1, PC_UPDATE_STAGE_DATA = 2, PC_UPDATE_STAGE_END = 3, PC_UPDATE_STAGE_CONFIRM = 4 };
enum {
    PC_UPDATE_OK = 0,
    PC_UPDATE_NOT_NOW = 1,
    PC_UPDATE_TOO_LARGE = 2,
    PC_UPDATE_OLDER_VERSION = 3,
    PC_UPDATE_TAMPERED = 4,
    PC_UPDATE_BAD_OFFSET = 5,
    PC_UPDATE_HASH_MISMATCH = 6,
    PC_UPDATE_IMAGE_REJECTED = 7,
    PC_UPDATE_FLASH_ERROR = 8,
    PC_UPDATE_NO_SLOT = 9,
};

/* Signed by the epoch key in a RESPONSE: SHA-256(PC_CHALLENGE_DOMAIN || challenge). */
#define PC_CHALLENGE_DOMAIN "panicor-challenge-v1"

enum { PC_STATUS_OK = 0, PC_STATUS_INVALID_CONFIG = 1, PC_STATUS_SENSOR_NOT_READY = 2, PC_STATUS_TAMPERED = 3 };

typedef enum {
    PC_STATE_BASELINE = 0,
    PC_STATE_QUIET = 1,
    PC_STATE_MOTION = 2,
    PC_STATE_SENSOR_FAULT = 3,
} pc_state_t;

enum {
    PC_REASON_GYRO = 1 << 0,
    PC_REASON_ACCEL = 1 << 1,
    PC_REASON_TILT = 1 << 2,
    PC_REASON_ORIENTATION = 1 << 3,
    PC_REASON_SENSOR_TIMEOUT = 1 << 4,
    PC_REASON_SENSOR_RESET = 1 << 5,
    PC_REASON_SENSOR_ERROR = 1 << 6,
    PC_REASON_TAMPER = 1 << 7,   /* tamper mesh cut or shorted (PLAN.md C11) */
    PC_REASON_MAGNETIC = 1 << 8, /* magnetic field changed against the baseline (C13) */
    PC_REASON_SWITCH = 1 << 9,   /* a switch of the switch loop opened or its wire was cut (C34) */
};

typedef struct {
    uint16_t frame_rate_hz;
    uint16_t sensor_rate_hz;
    uint32_t gyro_mrad_s;
    uint32_t accel_mm_s2;
    uint32_t tilt_mdeg;
    uint32_t orientation_mdeg;
    uint16_t debounce_samples;
    uint16_t baseline_samples;
    uint32_t sensor_timeout_ms;
    uint32_t mag_delta_cut; /* 0.01 uT, 0 = off */
    uint8_t nonce[PC_NONCE_LEN]; /* session nonce, folded into the session chain (C17) */
    uint32_t inputs;             /* PC_INPUT_* (protocol v9) */
    /* protocol v10 (C34 #3): written to the sensor's empty user record; all zero = none */
    uint8_t sensor_label[PC_LABEL_LEN];
} pc_config_t;

/* CONFIG inputs */
enum {
    PC_INPUT_SWITCH = 1 << 0, /* NC switch loop to GND on the switch GPIO: open = motion (C34) */
    PC_INPUT_ALL = PC_INPUT_SWITCH,
};

/* STATUS device state flags (docs/protocol.md). */
enum {
    PC_STATE_FLAG_TAMPER_MARKER = 1 << 0,    /* one-time eFuse tamper marker set */
    PC_STATE_FLAG_SECURE_BOOT = 1 << 1,
    PC_STATE_FLAG_FLASH_ENCRYPTION = 1 << 2, /* release mode */
    PC_STATE_FLAG_JTAG_DISABLED = 1 << 3,
    PC_STATE_FLAG_SECURE_DOWNLOAD = 1 << 4,  /* ROM download mode restricted or disabled */
    PC_STATE_FLAG_EFUSE_IDENTITY = 1 << 5,
    PC_STATE_FLAG_UPDATE_PENDING = 1 << 6,   /* updated image, not yet confirmed (before this session) */
};

typedef struct {
    uint8_t result;
    uint8_t firmware[3];
    uint8_t config_echo[PC_CONFIG_LEN];
    /* since the current epoch (COMMIT) */
    uint32_t boot_count;
    uint32_t session_count;
    uint32_t tamper_count;
    uint16_t flags;
    /* session chain before this session; boot counts of the previous sessions, newest last */
    uint8_t chain_before[PC_CHAIN_LEN];
    uint32_t recent_boots[PC_RECENT_BOOTS];
    uint8_t sensor_label[PC_LABEL_LEN]; /* the sensor's user record at this start (v10) */
} pc_status_t;

typedef struct {
    uint32_t seq;
    uint32_t uptime_ms;
    uint8_t state;
    uint16_t reasons;
    uint16_t samples;
    uint32_t gyro_max_mrad_s;
    uint32_t accel_max_mm_s2;
    uint32_t tilt_max_mdeg;
    uint32_t orientation_max_mdeg;
    uint32_t mag_delta_max_cut; /* 0.01 uT */
    int32_t gyro_mrad_s[3];
    int32_t accel_mm_s2[3];
    int32_t mag_cut[3];
    int16_t rotation_q14[4];
} pc_telemetry_t;

bool pc_config_valid(const pc_config_t *c);
void pc_config_encode(const pc_config_t *c, uint8_t out[PC_CONFIG_LEN]);
void pc_config_decode(const uint8_t in[PC_CONFIG_LEN], pc_config_t *c);

void pc_status_encode(const pc_status_t *s, uint8_t out[PC_STATUS_LEN]);
void pc_telemetry_encode(const pc_telemetry_t *t, uint8_t out[PC_TELEMETRY_LEN]);
void pc_telemetry_decode(const uint8_t in[PC_TELEMETRY_LEN], pc_telemetry_t *t);

/* Encode a full message (type, len, body). Returns its length. */
size_t pc_msg_status(const pc_status_t *s, uint8_t out[2 + PC_STATUS_LEN]);
size_t pc_msg_telemetry(const pc_telemetry_t *t, uint8_t out[2 + PC_TELEMETRY_LEN]);
/* RESPONSE with a DER signature of 1..PC_SIG_MAX bytes; 0 if the length is invalid. */
size_t pc_msg_response(const uint8_t *sig, size_t sig_len, uint8_t out[2 + PC_RESPONSE_LEN]);
size_t pc_msg_update_ack(uint8_t stage, uint8_t status, uint32_t offset, uint8_t out[2 + PC_UPDATE_ACK_LEN]);

/* UPDATE_STATE (update mode, frozen): what the host checks before and after an update. */
typedef struct {
    char version[32];        /* esp_app_desc_t.version, NUL-padded */
    char project[32];        /* esp_app_desc_t.project_name */
    uint32_t app_secure_version;
    uint32_t efuse_secure_version;
    uint32_t bootloader_version;
    uint8_t pending;         /* 1: running an updated image not yet confirmed */
    uint8_t self_check_ok;   /* 1: keystore and sensor came up at this boot */
    uint16_t flags;          /* STATUS flags */
    uint32_t boot_count;
    uint32_t session_count;
    uint32_t tamper_count;
    uint8_t chain[32];       /* current session chain (update sessions are not counted) */
} pc_update_state_t;
size_t pc_msg_update_state(const pc_update_state_t *s, uint8_t out[2 + PC_UPDATE_STATE_LEN]);

/* LOG (device -> host, sessions only): one log line. */
typedef struct {
    uint32_t seq;      /* per boot, counting from 0 */
    uint16_t dropped;  /* lines lost to a full buffer just before this one */
    uint8_t level;     /* 'E', 'W', 'I', 'D', 'V' or '?' */
    uint8_t len;       /* 1..PC_LOG_TEXT */
    uint8_t text[PC_LOG_TEXT];
} pc_log_t;
size_t pc_msg_log(const pc_log_t *l, uint8_t out[2 + PC_LOG_LEN]);

/* ATTEST_DATA: `len` (0..PC_ATTEST_CHUNK) bytes of the bundle at `offset` out of `total`. */
size_t pc_msg_attest_data(uint8_t status, uint16_t total, uint16_t offset, const uint8_t *data, size_t len,
                          uint8_t out[2 + PC_ATTEST_DATA_LEN]);

/* Strict stream decoder for host -> device messages (CONFIG, CHALLENGE, UPDATE_*). */
typedef struct {
    uint8_t buf[PC_MSG_MAX];
    size_t have;
} pc_msg_rx_t;

typedef enum {
    PC_MSG_RX_MORE = 0,
    PC_MSG_RX_CONFIG = 1,
    PC_MSG_RX_CHALLENGE = 2,
    PC_MSG_RX_UPDATE_BEGIN = 3,
    PC_MSG_RX_UPDATE_DATA = 4,
    PC_MSG_RX_UPDATE_END = 5,
    PC_MSG_RX_UPDATE_QUERY = 6,
    PC_MSG_RX_UPDATE_CONFIRM = 7,
    PC_MSG_RX_UPDATE_BEGIN_BOOTLOADER = 8,
    PC_MSG_RX_ATTEST_REQUEST = 9,
    PC_MSG_RX_UPDATE_BEGIN_TEE = 10,
    PC_MSG_RX_ERROR = -1,
} pc_msg_rx_result_t;

typedef struct {
    uint32_t size;
    uint32_t secure_version;
    uint8_t sha256[32];
} pc_update_begin_t;

typedef struct {
    uint32_t offset;
    uint16_t len; /* 1..PC_UPDATE_CHUNK */
    uint8_t data[PC_UPDATE_CHUNK];
} pc_update_data_t;

typedef struct {
    pc_config_t config;                    /* PC_MSG_RX_CONFIG */
    uint8_t challenge[PC_CHALLENGE_LEN];   /* PC_MSG_RX_CHALLENGE */
    pc_update_begin_t begin;               /* PC_MSG_RX_UPDATE_BEGIN, _BEGIN_BOOTLOADER, _BEGIN_TEE */
    pc_update_data_t data;                 /* PC_MSG_RX_UPDATE_DATA */
    struct {
        uint8_t nonce[PC_ATTEST_NONCE_LEN];
        uint16_t offset;
    } attest;                              /* PC_MSG_RX_ATTEST_REQUEST */
} pc_host_msg_t;

void pc_msg_rx_init(pc_msg_rx_t *rx);
/* Push bytes; returns at the end of the first complete message, *consumed tells how many
 * bytes were used (push the rest again). */
pc_msg_rx_result_t pc_msg_rx_push(pc_msg_rx_t *rx, const uint8_t *data, size_t len, size_t *consumed,
                                  pc_host_msg_t *out);

#ifdef __cplusplus
}
#endif
