/* BNO08x SHTP / SH-2 framing and report parsing. Portable C (host-testable).
 * Sources: CEVA BNO08X datasheet 1000-3927, SH-2 reference manual 1000-3625,
 * SHTP 1000-3535. See hardware/research.md section 1.8. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SHTP_HEADER_LEN 4
#define SHTP_MAX_CARGO 512 /* we never request more; longer packets are drained */

enum {
    SHTP_CH_COMMAND = 0,
    SHTP_CH_EXECUTABLE = 1,
    SHTP_CH_CONTROL = 2,
    SHTP_CH_REPORTS = 3,
    SHTP_CH_WAKE_REPORTS = 4,
    SHTP_CH_GYRO_RV = 5,
};

enum {
    SH2_GYRO_CAL = 0x02,
    SH2_MAG_CAL = 0x03,
    SH2_LINEAR_ACCEL = 0x04,
    SH2_ROTATION_VECTOR = 0x05,
    SH2_GRAVITY = 0x06,
    SH2_GAME_ROTATION_VECTOR = 0x08,
    SH2_MAG_UNCAL = 0x0F,
    SH2_FRS_READ_RESPONSE = 0xF3,
    SH2_FRS_WRITE_RESPONSE = 0xF5,
    SH2_FRS_WRITE_DATA = 0xF6,
    SH2_FRS_WRITE_REQUEST = 0xF7,
    SH2_FRS_READ_REQUEST = 0xF4,
    SH2_PRODUCT_ID_RESPONSE = 0xF8,
    SH2_PRODUCT_ID_REQUEST = 0xF9,
    SH2_TIMESTAMP_REBASE = 0xFA,
    SH2_BASE_TIMESTAMP = 0xFB,
    SH2_GET_FEATURE_RESPONSE = 0xFC,
    SH2_SET_FEATURE = 0xFD,
};

/* FRS (flash record) types, SH-2 reference manual 1000-3625 section 4.3 */
#define SH2_FRS_SERIAL_NUMBER 0x4B4Bu /* one word: "a 32-bit number to identify a device" */
#define SH2_FRS_USER_RECORD 0x74B4u   /* host-writable, up to 64 words */

#define SHTP_EXEC_RESET_COMPLETE 1 /* hub -> host on channel 1 */
/* host -> hub commands on channel 1 (executable) */
#define SHTP_EXEC_CMD_RESET 1
#define SHTP_EXEC_CMD_ON 2
#define SHTP_EXEC_CMD_SLEEP 3

typedef struct {
    uint16_t length; /* total incl. header, continuation bit removed */
    bool continuation;
    uint8_t channel;
    uint8_t seq;
} shtp_header_t;

/* Returns false for the reserved 0xFFFF length. */
bool shtp_parse_header(const uint8_t h[SHTP_HEADER_LEN], shtp_header_t *out);

/* Build a packet: header + cargo. Returns total length or 0 if it does not fit. */
size_t shtp_build(uint8_t channel, uint8_t seq, const uint8_t *cargo, size_t cargo_len, uint8_t *out, size_t cap);

/* Set Feature command cargo (17 bytes): report at `interval_us`, no batching. */
void sh2_set_feature(uint8_t report_id, uint32_t interval_us, uint8_t out[17]);

/* Latest values decoded from input reports, in SI units. */
typedef struct {
    float gyro[3];
    float lin_accel[3];
    float gravity[3];
    float mag[3];
    float mag_raw[3];      /* uncalibrated field (hard-iron estimate not subtracted), uT */
    float quat[4];         /* i, j, k, real */
    uint8_t accuracy_quat; /* status bits 1:0 of the last rotation vector */
} sh2_values_t;

/* Called after each decoded report with its id; `vals` is already updated. */
typedef void (*sh2_report_cb)(void *ctx, uint8_t report_id, const sh2_values_t *vals);

/* Parse the cargo of a channel 3/4 packet. Returns the number of sensor reports decoded, or
 * -1 if an unknown report id or a truncated report was met (the rest cannot be delimited). */
int sh2_parse_input_reports(const uint8_t *cargo, size_t len, sh2_values_t *vals, sh2_report_cb cb, void *ctx);

#ifdef __cplusplus
}
#endif
