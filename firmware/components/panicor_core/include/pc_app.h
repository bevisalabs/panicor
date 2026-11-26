/* Application messages inside TLS (docs/protocol.md section 2). Portable C. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum { PC_MSG_TELEMETRY = 0x01, PC_MSG_STATUS = 0x02, PC_MSG_CONFIG = 0x10 };

#define PC_CONFIG_LEN 32
#define PC_STATUS_LEN (4 + PC_CONFIG_LEN + 16)
#define PC_TELEMETRY_LEN 80
#define PC_MSG_MAX (2 + PC_TELEMETRY_LEN)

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
} pc_config_t;

/* STATUS device state flags (docs/protocol.md). */
enum {
    PC_STATE_FLAG_TAMPER_MARKER = 1 << 0,    /* one-time eFuse tamper marker set */
    PC_STATE_FLAG_SECURE_BOOT = 1 << 1,
    PC_STATE_FLAG_FLASH_ENCRYPTION = 1 << 2, /* release mode */
    PC_STATE_FLAG_JTAG_DISABLED = 1 << 3,
    PC_STATE_FLAG_SECURE_DOWNLOAD = 1 << 4,
    PC_STATE_FLAG_EFUSE_IDENTITY = 1 << 5,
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

/* Strict stream decoder for host -> device messages (only CONFIG is accepted). */
typedef struct {
    uint8_t buf[PC_MSG_MAX];
    size_t have;
} pc_msg_rx_t;

typedef enum { PC_MSG_RX_MORE = 0, PC_MSG_RX_CONFIG = 1, PC_MSG_RX_ERROR = -1 } pc_msg_rx_result_t;

void pc_msg_rx_init(pc_msg_rx_t *rx);
/* Push bytes; on PC_MSG_RX_CONFIG, *consumed tells how many bytes were used. */
pc_msg_rx_result_t pc_msg_rx_push(pc_msg_rx_t *rx, const uint8_t *data, size_t len, size_t *consumed,
                                  pc_config_t *out);

#ifdef __cplusplus
}
#endif
