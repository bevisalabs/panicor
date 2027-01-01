#define _GNU_SOURCE /* memmem */
/* Host-run unit tests for panicor_core and the portable part of bno08x.
 * Build and run: make -C firmware/components/panicor_core/test */
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bno08x_proto.h"
#include "pc_app.h"
#include "pc_detect.h"
#include "pc_link.h"
#include "pc_mesh.h"
#include "pc_security.h"
#include "pc_harden.h"
#include "pc_tbs.h"
#include "tbs_vectors.h"
#include "pc_version.h"

#ifndef VECTORS_PATH
#error "VECTORS_PATH must point to docs/test-vectors/vectors.txt"
#endif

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

/* ---------- test vectors ---------- */

static int load_vector(const char *name, uint8_t *out, size_t cap)
{
    FILE *f = fopen(VECTORS_PATH, "r");
    if (!f) {
        perror(VECTORS_PATH);
        exit(2);
    }
    char line[1024];
    size_t nlen = strlen(name);
    int result = -1;
    while (fgets(line, sizeof(line), f)) {
        if (strncmp(line, name, nlen) != 0 || strncmp(line + nlen, " = ", 3) != 0) {
            continue;
        }
        const char *h = line + nlen + 3;
        size_t n = 0;
        while (h[0] && h[1] && h[0] != '\n') {
            unsigned v;
            if (n >= cap || sscanf(h, "%2x", &v) != 1) {
                fclose(f);
                return -1;
            }
            out[n++] = (uint8_t)v;
            h += 2;
        }
        result = (int)n;
        break;
    }
    fclose(f);
    if (result < 0) {
        fprintf(stderr, "vector %s not found\n", name);
        exit(2);
    }
    return result;
}

static int feed_frame(pc_link_rx_t *rx, pc_frame_t *f, const uint8_t *b, size_t n)
{
    int got = 0;
    for (size_t i = 0; i < n; i++) {
        got += pc_link_rx_byte(rx, f, b[i]);
    }
    return got;
}

static void test_link_vectors(void)
{
    static const struct {
        const char *name;
        uint8_t kind;
    } cases[] = {
        {"link_hello_session", PC_KIND_HELLO},  {"link_hello_provision", PC_KIND_HELLO},
        {"link_hello_ack_ok", PC_KIND_HELLO_ACK}, {"link_tls_3", PC_KIND_TLS},
        {"link_prov_req_info", PC_KIND_PROV_REQ}, {"link_prov_req_genkey", PC_KIND_PROV_REQ},
        {"link_prov_req_genkey_burn", PC_KIND_PROV_REQ},
    };
    for (size_t c = 0; c < sizeof(cases) / sizeof(cases[0]); c++) {
        uint8_t v[64], enc[64];
        int n = load_vector(cases[c].name, v, sizeof(v));
        CHECK(n > PC_LINK_HEADER_LEN);
        pc_link_rx_t rx;
        static pc_frame_t f;
        pc_link_rx_init(&rx);
        CHECK(feed_frame(&rx, &f, v, (size_t)n) == 1);
        CHECK(f.kind == cases[c].kind);
        CHECK(f.len == n - PC_LINK_HEADER_LEN);
        size_t m = pc_link_encode(f.kind, f.payload, f.len, enc, sizeof(enc));
        CHECK(m == (size_t)n && memcmp(enc, v, m) == 0);
    }
}

static void test_link_resync(void)
{
    uint8_t v[64];
    int n = load_vector("link_hello_session", v, sizeof(v));
    pc_link_rx_t rx;
    static pc_frame_t f;
    pc_link_rx_init(&rx);

    /* Garbage, a false magic start, bad kind, oversize length, then a valid frame. */
    const uint8_t junk[] = {0x00, 'P', 'P', 'X', 'P', 'K', 0x77, 'P', 'K', 0x03, 0x01, 0x04};
    CHECK(feed_frame(&rx, &f, junk, sizeof(junk)) == 0);
    CHECK(rx.errors >= 3);
    CHECK(feed_frame(&rx, &f, v, (size_t)n) == 1);
    CHECK(f.kind == PC_KIND_HELLO && f.len == 2 && f.payload[0] == PC_PROTOCOL_VERSION && f.payload[1] == 1);

    /* "PPK" must still sync. */
    pc_link_rx_init(&rx);
    const uint8_t ppk[] = {'P'};
    feed_frame(&rx, &f, ppk, 1);
    CHECK(feed_frame(&rx, &f, v, (size_t)n) == 1);

    /* Zero-length frame and maximum length. */
    pc_link_rx_init(&rx);
    const uint8_t empty[] = {'P', 'K', PC_KIND_PROV_REQ, 0, 0};
    CHECK(feed_frame(&rx, &f, empty, sizeof(empty)) == 1 && f.len == 0);
    static uint8_t big[PC_LINK_HEADER_LEN + PC_LINK_MAX_PAYLOAD + 1];
    static uint8_t payload[PC_LINK_MAX_PAYLOAD + 1];
    memset(payload, 0xA5, sizeof(payload));
    size_t m = pc_link_encode(PC_KIND_TLS, payload, PC_LINK_MAX_PAYLOAD, big, sizeof(big));
    CHECK(m == PC_LINK_HEADER_LEN + PC_LINK_MAX_PAYLOAD);
    CHECK(feed_frame(&rx, &f, big, m) == 1 && f.len == PC_LINK_MAX_PAYLOAD);
    CHECK(pc_link_encode(PC_KIND_TLS, payload, PC_LINK_MAX_PAYLOAD + 1, big, sizeof(big)) == 0);
    CHECK(pc_link_encode(PC_KIND_TLS, payload, 10, big, 14) == 0);
}

/* ---------- application messages ---------- */

static pc_config_t vector_config(void)
{
    pc_config_t c = {
        .frame_rate_hz = 50,
        .sensor_rate_hz = 100,
        .gyro_mrad_s = 150,
        .accel_mm_s2 = 400,
        .tilt_mdeg = 3000,
        .orientation_mdeg = 10000,
        .debounce_samples = 3,
        .baseline_samples = 50,
        .sensor_timeout_ms = 200,
        .mag_delta_cut = 1000,
        .inputs = PC_INPUT_SWITCH,
    };
    for (int i = 0; i < PC_NONCE_LEN; i++) {
        c.nonce[i] = (uint8_t)(0xA0 + i);
    }
    for (int i = 0; i < PC_LABEL_LEN; i++) {
        c.sensor_label[i] = (uint8_t)(0xC0 + i);
    }
    return c;
}

static void test_messages(void)
{
    uint8_t v[256], enc[256];

    /* CONFIG: decode through the strict stream decoder, in two chunks. */
    int n = load_vector("msg_config", v, sizeof(v));
    CHECK(n == 2 + PC_CONFIG_LEN);
    pc_msg_rx_t rx;
    pc_msg_rx_init(&rx);
    pc_host_msg_t hm;
    size_t used;
    CHECK(pc_msg_rx_push(&rx, v, 7, &used, &hm) == PC_MSG_RX_MORE && used == 7);
    CHECK(pc_msg_rx_push(&rx, v + 7, (size_t)n - 7, &used, &hm) == PC_MSG_RX_CONFIG);
    CHECK(used == (size_t)n - 7);
    pc_config_t want = vector_config();
    CHECK(memcmp(&hm.config, &want, sizeof(want)) == 0);
    CHECK(pc_config_valid(&hm.config));
    pc_config_encode(&hm.config, enc);
    CHECK(memcmp(enc, v + 2, PC_CONFIG_LEN) == 0);

    /* CHALLENGE after a CONFIG in the same chunk: one message per call. */
    uint8_t two[2 + PC_CONFIG_LEN + 2 + PC_CHALLENGE_LEN];
    memcpy(two, v, (size_t)n);
    int m = load_vector("msg_challenge", two + n, sizeof(two) - (size_t)n);
    CHECK(m == 2 + PC_CHALLENGE_LEN);
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, two, sizeof(two), &used, &hm) == PC_MSG_RX_CONFIG && used == (size_t)n);
    CHECK(pc_msg_rx_push(&rx, two + used, sizeof(two) - used, &used, &hm) == PC_MSG_RX_CHALLENGE);
    CHECK(hm.challenge[0] == 0x00 && hm.challenge[31] == 0x1F);

    /* RESPONSE: 70-byte DER signature, padded. */
    n = load_vector("msg_response", v, sizeof(v));
    CHECK(n == 2 + PC_RESPONSE_LEN);
    CHECK(pc_msg_response(v + 3, v[2], enc) == (size_t)n && memcmp(enc, v, (size_t)n) == 0);
    CHECK(pc_msg_response(v + 3, 0, enc) == 0 && pc_msg_response(v + 3, PC_SIG_MAX + 1, enc) == 0);

    /* The decoder rejects other types and lengths. */
    pc_msg_rx_init(&rx);
    const uint8_t wrong_type[] = {PC_MSG_TELEMETRY};
    CHECK(pc_msg_rx_push(&rx, wrong_type, 1, &used, &hm) == PC_MSG_RX_ERROR);
    pc_msg_rx_init(&rx);
    const uint8_t wrong_len[] = {PC_MSG_CONFIG, PC_CONFIG_LEN + 1};
    CHECK(pc_msg_rx_push(&rx, wrong_len, 2, &used, &hm) == PC_MSG_RX_ERROR);
    pc_msg_rx_init(&rx);
    const uint8_t wrong_clen[] = {PC_MSG_CHALLENGE, PC_CHALLENGE_LEN - 1};
    CHECK(pc_msg_rx_push(&rx, wrong_clen, 2, &used, &hm) == PC_MSG_RX_ERROR);

    /* STATUS */
    n = load_vector("msg_status", v, sizeof(v));
    pc_status_t s = {.result = 0, .firmware = {1, 2, 3}, .boot_count = 7, .session_count = 42, .tamper_count = 0,
                     .flags = PC_STATE_FLAG_SECURE_BOOT | PC_STATE_FLAG_FLASH_ENCRYPTION | PC_STATE_FLAG_JTAG_DISABLED |
                              PC_STATE_FLAG_SECURE_DOWNLOAD | PC_STATE_FLAG_EFUSE_IDENTITY};
    pc_config_encode(&want, s.config_echo);
    static const uint32_t recent[PC_RECENT_BOOTS] = {0, 0, 5, 6, 6, 6, 7, 7};
    for (int i = 0; i < PC_CHAIN_LEN; i++) {
        s.chain_before[i] = (uint8_t)(0x40 + i);
    }
    memcpy(s.recent_boots, recent, sizeof(recent));
    for (int i = 0; i < PC_LABEL_LEN; i++) {
        s.sensor_label[i] = (uint8_t)(0xD0 + i);
    }
    CHECK(pc_msg_status(&s, enc) == (size_t)n && memcmp(enc, v, (size_t)n) == 0);
    n = load_vector("msg_status_tampered", v, sizeof(v));
    memset(s.sensor_label, 0, sizeof(s.sensor_label));
    memset(s.chain_before, 0, sizeof(s.chain_before));
    memset(s.recent_boots, 0, sizeof(s.recent_boots));
    s.result = PC_STATUS_TAMPERED;
    s.session_count = 43;
    s.tamper_count = 1;
    s.flags |= PC_STATE_FLAG_TAMPER_MARKER;
    CHECK(pc_msg_status(&s, enc) == (size_t)n && memcmp(enc, v, (size_t)n) == 0);

    /* TELEMETRY: decode, compare fields, re-encode. */
    static const char *const tv[] = {"msg_telemetry", "msg_telemetry_motion", "msg_telemetry_tamper",
                                     "msg_telemetry_magnetic"};
    for (int i = 0; i < 4; i++) {
        n = load_vector(tv[i], v, sizeof(v));
        CHECK(n == 2 + PC_TELEMETRY_LEN && v[0] == PC_MSG_TELEMETRY && v[1] == PC_TELEMETRY_LEN);
        pc_telemetry_t t;
        pc_telemetry_decode(v + 2, &t);
        CHECK(pc_msg_telemetry(&t, enc) == (size_t)n && memcmp(enc, v, (size_t)n) == 0);
        if (i == 0) {
            CHECK(t.seq == 0x01020304 && t.uptime_ms == 123456 && t.state == PC_STATE_QUIET);
            CHECK(t.samples == 2 && t.orientation_max_mdeg == 7800 && t.mag_delta_max_cut == 90);
            CHECK(t.gyro_mrad_s[0] == -5 && t.accel_mm_s2[1] == -200 && t.mag_cut[1] == -1250);
            CHECK(t.rotation_q14[2] == 16383 && t.rotation_q14[3] == -1);
        } else if (i == 1) {
            CHECK(t.state == PC_STATE_MOTION && t.reasons == (PC_REASON_GYRO | PC_REASON_TILT));
            CHECK(t.tilt_max_mdeg == 4100 && t.rotation_q14[3] == 16380);
        } else if (i == 2) {
            CHECK(t.state == PC_STATE_SENSOR_FAULT && t.reasons == PC_REASON_TAMPER);
        } else {
            CHECK(t.state == PC_STATE_MOTION && t.reasons == PC_REASON_MAGNETIC);
            CHECK(t.mag_delta_max_cut == 1234 && t.mag_cut[0] == 2600);
        }
    }
}

/* Update mode (C30b.6): FROZEN since firmware 1.0. The fixed hex below is the contract every
 * firmware keeps; vectors.txt must still produce it, and the encoders must match it. */
static int hex_decode(const char *h, uint8_t *out, size_t cap)
{
    size_t n = strlen(h) / 2;
    if (n > cap) {
        return -1;
    }
    for (size_t i = 0; i < n; i++) {
        unsigned v;
        if (sscanf(h + 2 * i, "%2x", &v) != 1) {
            return -1;
        }
        out[i] = (uint8_t)v;
    }
    return (int)n;
}

static void test_update_mode_frozen(void)
{
    static const struct {
        const char *name, *hex;
    } golden[] = {
        {"link_hello_update", "504b0102000103"},
        {"link_hello_ack_update", "504b020300010300"},
        {"msg_update_query", "150400000000"},
        {"msg_update_confirm", "160400000000"},
        {"msg_update_ack_confirm", "04080400000000000000"},
        {"msg_update_state", "058001000000312e302e3000000000000000000000000000000000000000000000000000000070616e69636f720000000000000000000000000000000000000000000000000002000000010000000100000001013e00080000002b00000000000000606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f"},
        {"msg_update_begin", "12280000070001000000a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf"},
        {"msg_update_data", "13f8d002000025000000303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f50515253540000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"},
        {"msg_update_end", "140400000000"},
        {"msg_update_ack", "040802000000f5020000"},
        {"msg_update_begin_bootloader", "172800b0000002000000a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf"},
    };
    uint8_t g[300], v[300];
    for (size_t i = 0; i < sizeof(golden) / sizeof(golden[0]); i++) {
        int n = hex_decode(golden[i].hex, g, sizeof(g));
        int m = load_vector(golden[i].name, v, sizeof(v));
        CHECK(n > 0 && n == m && memcmp(g, v, (size_t)n) == 0);
    }

    /* HELLO: update mode is version 1 whatever the main protocol version */
    uint8_t av = 0;
    CHECK(pc_hello_check(1, PC_MODE_UPDATE, &av) == PC_ACK_OK && av == 1);
    CHECK(pc_hello_check(2, PC_MODE_UPDATE, &av) == PC_ACK_UNSUPPORTED_VERSION && av == 1);
    CHECK(pc_hello_check(PC_PROTOCOL_VERSION, PC_MODE_UPDATE, &av) == (PC_PROTOCOL_VERSION == 1 ? PC_ACK_OK : PC_ACK_UNSUPPORTED_VERSION));
    CHECK(pc_hello_check(PC_PROTOCOL_VERSION, PC_MODE_SESSION, &av) == PC_ACK_OK && av == PC_PROTOCOL_VERSION);
    CHECK(pc_hello_check(PC_PROTOCOL_VERSION - 1, PC_MODE_SESSION, &av) == PC_ACK_UNSUPPORTED_VERSION);
    CHECK(pc_hello_check(PC_PROTOCOL_VERSION, 9, &av) == PC_ACK_UNSUPPORTED_MODE);
    CHECK(PC_UPDATE_PROTOCOL_VERSION == 1 && PC_MODE_UPDATE == 3);

    /* QUERY / CONFIRM: strict */
    pc_msg_rx_t rx;
    pc_host_msg_t hm;
    size_t used;
    int n = load_vector("msg_update_query", v, sizeof(v));
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_UPDATE_QUERY);
    v[5] = 1;
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_ERROR);
    n = load_vector("msg_update_confirm", v, sizeof(v));
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_UPDATE_CONFIRM);
    n = load_vector("msg_update_begin_bootloader", v, sizeof(v));
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_UPDATE_BEGIN_BOOTLOADER);
    CHECK(hm.begin.size == 45056 && hm.begin.secure_version == 2 && hm.begin.sha256[0] == 0xA0);

    /* STATE and the confirm ACK, byte for byte */
    pc_update_state_t st = {.app_secure_version = 2, .efuse_secure_version = 1, .bootloader_version = 1,
                            .pending = 1, .self_check_ok = 1, .flags = 0x003E,
                            .boot_count = 8, .session_count = 43, .tamper_count = 0};
    strcpy(st.version, "1.0.0");
    strcpy(st.project, "panicor");
    for (int i = 0; i < 32; i++) {
        st.chain[i] = (uint8_t)(0x60 + i);
    }
    uint8_t out[2 + PC_UPDATE_STATE_LEN];
    n = load_vector("msg_update_state", v, sizeof(v));
    CHECK(pc_msg_update_state(&st, out) == (size_t)n && memcmp(out, v, (size_t)n) == 0);
    uint8_t ack[2 + PC_UPDATE_ACK_LEN];
    n = load_vector("msg_update_ack_confirm", v, sizeof(v));
    CHECK(pc_msg_update_ack(PC_UPDATE_STAGE_CONFIRM, PC_UPDATE_OK, 0, ack) == (size_t)n && memcmp(ack, v, (size_t)n) == 0);
}

static void test_log_message(void)
{
    uint8_t v[2 + PC_LOG_LEN + 8], out[2 + PC_LOG_LEN];
    int n = load_vector("msg_log", v, sizeof(v));
    const char *text = "W (1234) session: session failed: -0x7280";
    pc_log_t l = {.seq = 17, .dropped = 2, .level = 'W', .len = (uint8_t)strlen(text)};
    memcpy(l.text, text, l.len);
    CHECK(n == 2 + PC_LOG_LEN && pc_msg_log(&l, out) == (size_t)n && memcmp(out, v, (size_t)n) == 0);
    l.len = 200; /* clipped to PC_LOG_TEXT */
    pc_msg_log(&l, out);
    CHECK(out[2 + 7] == PC_LOG_TEXT);
}

/* C46: UPDATE_BEGIN_TEE (update mode extension; the frozen messages are untouched) */
static void test_update_begin_tee(void)
{
    uint8_t v[2 + PC_UPDATE_BEGIN_LEN + 8];
    pc_msg_rx_t rx;
    pc_host_msg_t hm;
    size_t used;
    int n = load_vector("msg_update_begin_tee", v, sizeof(v));
    pc_msg_rx_init(&rx);
    CHECK(n == 2 + PC_UPDATE_BEGIN_LEN && pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_UPDATE_BEGIN_TEE);
    CHECK(hm.begin.size == 196608 && hm.begin.secure_version == 1 && hm.begin.sha256[0] == 0xA0);
}

/* C46: attestation request and data (protocol v12) */
static void test_attest_messages(void)
{
    uint8_t v[2 + PC_ATTEST_DATA_LEN + 8], out[2 + PC_ATTEST_DATA_LEN], chunk[PC_ATTEST_CHUNK];
    for (int i = 0; i < PC_ATTEST_CHUNK; i++) {
        chunk[i] = (uint8_t)(i * 7);
    }
    int n = load_vector("msg_attest_data", v, sizeof(v));
    CHECK(n == 2 + PC_ATTEST_DATA_LEN && pc_msg_attest_data(PC_ATTEST_OK, 1234, 400, chunk, 200, out) == (size_t)n &&
          memcmp(out, v, (size_t)n) == 0);
    n = load_vector("msg_attest_data_last", v, sizeof(v));
    CHECK(pc_msg_attest_data(PC_ATTEST_OK, 1234, 1200, chunk, 34, out) == (size_t)n && memcmp(out, v, (size_t)n) == 0);
    n = load_vector("msg_attest_data_unsupported", v, sizeof(v));
    CHECK(pc_msg_attest_data(PC_ATTEST_UNSUPPORTED, 0, 0, NULL, 0, out) == (size_t)n && memcmp(out, v, (size_t)n) == 0);
    CHECK(pc_msg_attest_data(PC_ATTEST_OK, 1, 0, chunk, PC_ATTEST_CHUNK + 1, out) == 0);
    CHECK(pc_msg_attest_data(PC_ATTEST_OK, 1, 0, NULL, 5, out) == 0);

    pc_msg_rx_t rx;
    pc_host_msg_t hm;
    size_t used;
    n = load_vector("msg_attest_request", v, sizeof(v));
    pc_msg_rx_init(&rx);
    CHECK(n == 2 + PC_ATTEST_REQUEST_LEN && pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_ATTEST_REQUEST);
    CHECK(used == (size_t)n && hm.attest.offset == 400 && hm.attest.nonce[0] == 0xA0 && hm.attest.nonce[31] == 0xBF);
    v[2 + 35] = 1; /* reserved must be 0 */
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_ERROR);
}

static void test_update_messages(void)
{
    uint8_t v[2 + PC_UPDATE_DATA_LEN + 8], enc[16];
    pc_msg_rx_t rx;
    pc_host_msg_t hm;
    size_t used;

    int n = load_vector("msg_update_begin", v, sizeof(v));
    CHECK(n == 2 + PC_UPDATE_BEGIN_LEN);
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_UPDATE_BEGIN && used == (size_t)n);
    CHECK(hm.begin.size == 458752 && hm.begin.secure_version == 1 && hm.begin.sha256[0] == 0xA0 && hm.begin.sha256[31] == 0xBF);

    n = load_vector("msg_update_data", v, sizeof(v));
    CHECK(n == 2 + PC_UPDATE_DATA_LEN);
    pc_msg_rx_init(&rx);
    /* in three pieces */
    CHECK(pc_msg_rx_push(&rx, v, 1, &used, &hm) == PC_MSG_RX_MORE);
    CHECK(pc_msg_rx_push(&rx, v + 1, 100, &used, &hm) == PC_MSG_RX_MORE);
    CHECK(pc_msg_rx_push(&rx, v + 101, (size_t)n - 101, &used, &hm) == PC_MSG_RX_UPDATE_DATA);
    CHECK(hm.data.offset == 720 && hm.data.len == 37 && hm.data.data[0] == 0x30 && hm.data.data[36] == 0x30 + 36);
    /* strict: non-zero padding, zero length, oversize length */
    v[n - 1] = 1;
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_ERROR);
    v[n - 1] = 0;
    v[6] = 0;
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_ERROR);
    v[6] = 241;
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_ERROR);

    n = load_vector("msg_update_end", v, sizeof(v));
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_UPDATE_END);
    v[2] = 1;
    pc_msg_rx_init(&rx);
    CHECK(pc_msg_rx_push(&rx, v, (size_t)n, &used, &hm) == PC_MSG_RX_ERROR);

    n = load_vector("msg_update_ack", v, sizeof(v));
    CHECK(pc_msg_update_ack(PC_UPDATE_STAGE_DATA, PC_UPDATE_OK, 757, enc) == (size_t)n && memcmp(enc, v, (size_t)n) == 0);
    n = load_vector("msg_update_ack_refused", v, sizeof(v));
    CHECK(pc_msg_update_ack(PC_UPDATE_STAGE_BEGIN, PC_UPDATE_OLDER_VERSION, 0, enc) == (size_t)n &&
          memcmp(enc, v, (size_t)n) == 0);
}

static void test_config_validation(void)
{
    pc_config_t base = vector_config();
    pc_config_t c;
    CHECK(pc_config_valid(&base));

#define BAD(field, value)                                                                          \
    do {                                                                                           \
        c = base;                                                                                  \
        c.field = value;                                                                           \
        CHECK(!pc_config_valid(&c));                                                               \
    } while (0)
#define GOOD(field, value)                                                                         \
    do {                                                                                           \
        c = base;                                                                                  \
        c.field = value;                                                                           \
        CHECK(pc_config_valid(&c));                                                                \
    } while (0)

    BAD(inputs, 2u);
    BAD(inputs, 0x80000000u);
    GOOD(inputs, 0u);
    BAD(frame_rate_hz, 0);
    BAD(frame_rate_hz, 201);
    GOOD(frame_rate_hz, 1);
    BAD(sensor_rate_hz, 9);
    BAD(sensor_rate_hz, 401);
    BAD(sensor_rate_hz, 40); /* below frame rate 50 */
    GOOD(sensor_rate_hz, 50);
    BAD(debounce_samples, 0);
    BAD(debounce_samples, 1001);
    BAD(baseline_samples, 0);
    BAD(sensor_timeout_ms, 9);
    BAD(sensor_timeout_ms, 10001);
    BAD(gyro_mrad_s, 35001);
    BAD(tilt_mdeg, 180001);

    BAD(mag_delta_cut, 50001);
    GOOD(mag_delta_cut, 0);

    c = base;
    c.gyro_mrad_s = c.accel_mm_s2 = c.tilt_mdeg = c.orientation_mdeg = c.mag_delta_cut = 0;
    CHECK(!pc_config_valid(&c)); /* at least one detector must be enabled */
    c.tilt_mdeg = 1;
    CHECK(pc_config_valid(&c));
    c.tilt_mdeg = 0;
    c.mag_delta_cut = 1;
    CHECK(pc_config_valid(&c));
#undef BAD
#undef GOOD
}

/* ---------- detection ---------- */

#define DEG2RAD 0.01745329252f

static pc_sample_t still(void)
{
    pc_sample_t s;
    memset(&s, 0, sizeof(s));
    s.gravity[2] = 9.81f;
    s.quat[3] = 1.0f;
    s.mag[0] = 30.0f;
    s.mag_raw[0] = 30.0f;
    s.mag_raw[2] = 40.0f;
    return s;
}

/* Rotation of `deg` about the z axis (heading change). */
static void quat_z(float deg, float q[4])
{
    float h = deg * DEG2RAD / 2.0f;
    q[0] = 0.0f;
    q[1] = 0.0f;
    q[2] = sinf(h);
    q[3] = cosf(h);
}

static pc_detect_t armed(pc_config_t cfg)
{
    pc_detect_t d;
    pc_detect_init(&d, &cfg);
    pc_sample_t s = still();
    for (uint16_t i = 0; i < cfg.baseline_samples; i++) {
        CHECK(pc_detect_sample(&d, &s) == (i + 1u < cfg.baseline_samples ? PC_STATE_BASELINE : PC_STATE_QUIET));
    }
    return d;
}

static void test_detect_quiet_and_debounce(void)
{
    pc_detect_t d = armed(vector_config());
    CHECK(d.state == PC_STATE_QUIET && d.reasons == 0);

    pc_sample_t s = still();
    for (int i = 0; i < 200; i++) {
        /* Noise below every threshold. */
        s.gyro[0] = (i & 1) ? 0.05f : -0.05f;
        s.lin_accel[1] = (i & 1) ? 0.1f : -0.1f;
        CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    }

    /* Two samples over the gyro threshold, then one below: no trigger (debounce 3). */
    s = still();
    s.gyro[2] = 0.2f;
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    pc_sample_t calm = still();
    CHECK(pc_detect_sample(&d, &calm) == PC_STATE_QUIET);

    /* Three consecutive: MOTION with the gyro reason, latched afterwards. */
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_MOTION);
    CHECK(d.reasons == PC_REASON_GYRO);
    for (int i = 0; i < 10; i++) {
        CHECK(pc_detect_sample(&d, &calm) == PC_STATE_MOTION);
    }

    pc_telemetry_t t;
    memset(&t, 0, sizeof(t));
    pc_detect_snapshot(&d, &t);
    CHECK(t.state == PC_STATE_MOTION && t.reasons == PC_REASON_GYRO);
    CHECK(t.gyro_max_mrad_s >= 199 && t.gyro_max_mrad_s <= 201);
    CHECK(t.rotation_q14[3] == 16384 && t.mag_cut[0] == 3000);
    CHECK(d.samples == 0 && d.gyro_max == 0); /* aggregates reset */
}

static void test_detect_accel(void)
{
    pc_config_t cfg = vector_config();
    cfg.debounce_samples = 1;
    pc_detect_t d = armed(cfg);
    pc_sample_t s = still();
    s.lin_accel[0] = 0.3f;
    s.lin_accel[1] = 0.3f; /* |a| = 0.424 > 0.4 */
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_MOTION);
    CHECK(d.reasons == PC_REASON_ACCEL);
}

static void test_detect_motion_during_baseline(void)
{
    pc_config_t cfg = vector_config();
    pc_detect_t d;
    pc_detect_init(&d, &cfg);
    pc_sample_t s = still();
    s.gyro[0] = 1.0f;
    pc_detect_sample(&d, &s);
    pc_detect_sample(&d, &s);
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_MOTION);
    CHECK(d.reasons == PC_REASON_GYRO);
}

/* A slow tilt never exceeds the rate thresholds but crosses the tilt threshold. */
/* Sliding without rotating: only the magnetic field changes (0.05 uT per sample). */
static void test_detect_magnetic(void)
{
    pc_config_t cfg = vector_config(); /* 10 uT */
    pc_detect_t d = armed(cfg);
    pc_state_t st = PC_STATE_QUIET;
    float delta = 0.0f;
    int steps = 0;
    while (st == PC_STATE_QUIET && steps < 1000) {
        delta += 0.05f;
        pc_sample_t s = still();
        s.mag_raw[1] += delta;
        st = pc_detect_sample(&d, &s);
        steps++;
    }
    CHECK(st == PC_STATE_MOTION);
    CHECK(d.reasons == PC_REASON_MAGNETIC);
    CHECK(delta > 10.0f && delta < 10.2f); /* threshold + debounce (3 samples) */
    pc_telemetry_t t;
    pc_detect_snapshot(&d, &t);
    CHECK(t.mag_delta_max_cut > 1000 && t.mag_delta_max_cut < 1020);

    /* Noise of +-2 uT never triggers; with the threshold off a large change does not either. */
    d = armed(cfg);
    for (int i = 0; i < 500; i++) {
        pc_sample_t s = still();
        s.mag_raw[i % 3] += (i & 1) ? 2.0f : -2.0f;
        CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    }
    cfg.mag_delta_cut = 0;
    d = armed(cfg);
    for (int i = 0; i < 10; i++) {
        pc_sample_t s = still();
        s.mag_raw[0] += 50.0f;
        CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    }
    /* The baseline is the mean, so a constant offset of the field itself never counts. */
    cfg.mag_delta_cut = 1000;
    pc_detect_init(&d, &cfg);
    for (int i = 0; i < cfg.baseline_samples + 100; i++) {
        pc_sample_t s = still();
        s.mag_raw[0] = 200.0f;
        CHECK(pc_detect_sample(&d, &s) != PC_STATE_MOTION);
    }
}

static void test_detect_slow_tilt(void)
{
    pc_config_t cfg = vector_config();
    cfg.orientation_mdeg = 0;
    pc_detect_t d = armed(cfg);
    pc_state_t st = PC_STATE_QUIET;
    float deg = 0.0f;
    int steps = 0;
    while (st == PC_STATE_QUIET && steps < 1000) {
        deg += 0.01f; /* 1 deg/s at 100 Hz */
        pc_sample_t s = still();
        s.gyro[0] = 1.0f * DEG2RAD;
        s.gravity[1] = 9.81f * sinf(deg * DEG2RAD);
        s.gravity[2] = 9.81f * cosf(deg * DEG2RAD);
        st = pc_detect_sample(&d, &s);
        steps++;
    }
    CHECK(st == PC_STATE_MOTION);
    CHECK(d.reasons == PC_REASON_TILT);
    CHECK(deg > 3.0f && deg < 3.1f);
}

/* Rotating about the vertical axis leaves gravity unchanged: only orientation catches it. */
static void test_detect_heading(void)
{
    pc_config_t cfg = vector_config();
    cfg.gyro_mrad_s = 0;
    pc_detect_t d = armed(cfg);
    pc_state_t st = PC_STATE_QUIET;
    float deg = 0.0f;
    while (st == PC_STATE_QUIET && deg < 30.0f) {
        deg += 0.1f;
        pc_sample_t s = still();
        quat_z(deg, s.quat);
        st = pc_detect_sample(&d, &s);
    }
    CHECK(st == PC_STATE_MOTION);
    CHECK(d.reasons == PC_REASON_ORIENTATION);
    CHECK(deg > 10.0f && deg < 10.6f);
}

static void test_detect_quat_sign(void)
{
    /* q and -q are the same rotation: no orientation change. */
    pc_detect_t d = armed(vector_config());
    pc_sample_t s = still();
    s.quat[3] = -1.0f;
    for (int i = 0; i < 10; i++) {
        CHECK(pc_detect_sample(&d, &s) == PC_STATE_QUIET);
    }
    float a[4], b[4];
    quat_z(20.0f, a);
    quat_z(20.0f, b);
    for (int i = 0; i < 4; i++) {
        b[i] = -b[i];
    }
    CHECK(pc_angle_between_quats_deg(a, b) < 0.1f);
    float z[4] = {0};
    CHECK(pc_angle_between_quats_deg(a, z) == 180.0f);
    float g[3] = {0, 0, 9.81f}, g0[3] = {0};
    CHECK(pc_angle_between_vectors_deg(g, g0) == 180.0f);
}

static void test_detect_fault(void)
{
    pc_detect_t d = armed(vector_config());
    pc_detect_fault(&d, PC_REASON_SENSOR_TIMEOUT);
    CHECK(d.state == PC_STATE_SENSOR_FAULT && d.reasons == PC_REASON_SENSOR_TIMEOUT);
    pc_sample_t s = still();
    s.gyro[0] = 5.0f;
    for (int i = 0; i < 5; i++) {
        CHECK(pc_detect_sample(&d, &s) == PC_STATE_SENSOR_FAULT);
    }

    /* A fault after motion keeps MOTION but adds the reason. */
    pc_config_t cfg = vector_config();
    cfg.debounce_samples = 1;
    d = armed(cfg);
    CHECK(pc_detect_sample(&d, &s) == PC_STATE_MOTION);
    pc_detect_fault(&d, PC_REASON_SENSOR_RESET);
    CHECK(d.state == PC_STATE_MOTION && d.reasons == (PC_REASON_GYRO | PC_REASON_SENSOR_RESET));
}

static void test_detect_nan(void)
{
    /* NaN must not hide motion in the angle metrics nor crash the converters. */
    pc_detect_t d = armed(vector_config());
    pc_sample_t s = still();
    s.gyro[0] = NAN;
    s.quat[0] = NAN;
    pc_detect_sample(&d, &s);
    pc_telemetry_t t;
    pc_detect_snapshot(&d, &t);
    CHECK(t.gyro_mrad_s[0] == 0);
}

/* ---------- SH-2 parsing ---------- */

static void put16(uint8_t *p, int16_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)((uint16_t)v >> 8);
}

static int cb_count;
static uint8_t cb_ids[8];

static void count_cb(void *ctx, uint8_t id, const sh2_values_t *v)
{
    (void)ctx;
    (void)v;
    if (cb_count < 8) {
        cb_ids[cb_count] = id;
    }
    cb_count++;
}

static void test_sh2(void)
{
    uint8_t hdr_bytes[4] = {0x15, 0x80, 0x03, 0x07};
    shtp_header_t h;
    CHECK(shtp_parse_header(hdr_bytes, &h));
    CHECK(h.length == 0x15 && h.continuation && h.channel == 3 && h.seq == 7);
    uint8_t ffff[4] = {0xFF, 0xFF, 0, 0};
    CHECK(!shtp_parse_header(ffff, &h));

    uint8_t pkt[32];
    const uint8_t cargo[2] = {SH2_PRODUCT_ID_REQUEST, 0};
    CHECK(shtp_build(2, 9, cargo, 2, pkt, sizeof(pkt)) == 6);
    CHECK(pkt[0] == 6 && pkt[1] == 0 && pkt[2] == 2 && pkt[3] == 9 && pkt[4] == 0xF9);
    CHECK(shtp_build(2, 9, cargo, 2, pkt, 5) == 0);

    uint8_t sf[17];
    sh2_set_feature(SH2_GYRO_CAL, 10000, sf);
    CHECK(sf[0] == 0xFD && sf[1] == 0x02 && sf[5] == 0x10 && sf[6] == 0x27 && sf[7] == 0 && sf[8] == 0);
    CHECK(sf[2] == 0 && sf[3] == 0 && sf[4] == 0 && sf[9] == 0 && sf[16] == 0);

    /* base timestamp + gyro + rotation vector + gravity in one cargo */
    uint8_t c[64];
    size_t n = 0;
    c[n++] = SH2_BASE_TIMESTAMP;
    n += 4;
    uint8_t *g = c + n;
    memset(g, 0, 10);
    g[0] = SH2_GYRO_CAL;
    put16(g + 4, 512);  /* 1.0 rad/s (Q9) */
    put16(g + 6, -256); /* -0.5 */
    put16(g + 8, 0);
    n += 10;
    uint8_t *r = c + n;
    memset(r, 0, 14);
    r[0] = SH2_ROTATION_VECTOR;
    r[2] = 0x03; /* accuracy high */
    put16(r + 10, 16384); /* real = 1.0 (Q14) */
    n += 14;
    uint8_t *gr = c + n;
    memset(gr, 0, 10);
    gr[0] = SH2_GRAVITY;
    put16(gr + 8, (int16_t)(9.8f * 256)); /* Q8 */
    n += 10;
    uint8_t *mu = c + n;
    memset(mu, 0, 16);
    mu[0] = SH2_MAG_UNCAL;
    put16(mu + 4, 30 * 16);  /* 30 uT (Q4) */
    put16(mu + 6, -5 * 16);
    put16(mu + 8, 40 * 16);
    put16(mu + 10, 7 * 16);  /* hard-iron bias, ignored */
    n += 16;

    sh2_values_t v;
    memset(&v, 0, sizeof(v));
    cb_count = 0;
    CHECK(sh2_parse_input_reports(c, n, &v, count_cb, NULL) == 4);
    CHECK(cb_count == 4 && cb_ids[0] == SH2_GYRO_CAL && cb_ids[1] == SH2_ROTATION_VECTOR &&
          cb_ids[2] == SH2_GRAVITY && cb_ids[3] == SH2_MAG_UNCAL);
    CHECK(v.mag_raw[0] == 30.0f && v.mag_raw[1] == -5.0f && v.mag_raw[2] == 40.0f);
    CHECK(v.gyro[0] == 1.0f && v.gyro[1] == -0.5f && v.gyro[2] == 0.0f);
    CHECK(v.quat[3] == 1.0f && v.accuracy_quat == 3);
    CHECK(fabsf(v.gravity[2] - 9.8f) < 0.01f);

    /* Truncated last report and unknown ids cannot be delimited. */
    CHECK(sh2_parse_input_reports(c, n - 1, &v, NULL, NULL) == -1);
    uint8_t unknown[10] = {0x42};
    CHECK(sh2_parse_input_reports(unknown, sizeof(unknown), &v, NULL, NULL) == -1);
    CHECK(sh2_parse_input_reports(c, 0, &v, NULL, NULL) == 0);
}

/* ---------- tamper mesh ---------- */

enum { LINE_INTACT, LINE_OPEN, LINE_GND, LINE_VCC, LINE_REPLAY, LINE_GLITCH_ONCE };

typedef struct {
    int mode;
    int out, pull;
    int reads;
    uint32_t replay;   /* LINE_REPLAY: an attacker feeds IN with this pattern */
    int glitches;      /* LINE_GLITCH_ONCE: number of reads still to corrupt */
} fake_line_t;

static void fl_drive(void *ctx, int level) { ((fake_line_t *)ctx)->out = level; }
static void fl_pull(void *ctx, int level) { ((fake_line_t *)ctx)->pull = level; }
static void fl_settle(void *ctx) { (void)ctx; }

static int fl_read(void *ctx)
{
    fake_line_t *l = ctx;
    int i = l->reads++;
    switch (l->mode) {
    case LINE_OPEN: return l->pull;
    case LINE_GND: return 0;
    case LINE_VCC: return 1;
    case LINE_REPLAY: return i < 32 ? (int)((l->replay >> i) & 1u) : i == 32;
    case LINE_GLITCH_ONCE:
        if (l->glitches > 0) {
            l->glitches--;
            return !l->out;
        }
        return l->out;
    default: return l->out;
    }
}

static int mesh_run(int mode, uint32_t p1, uint32_t p2, uint32_t replay, int glitches, fake_line_t *out)
{
    fake_line_t l = {.mode = mode, .out = 1, .pull = 1, .replay = replay, .glitches = glitches};
    pc_mesh_io_t io = {&l, fl_drive, fl_pull, fl_read, fl_settle};
    int ok = pc_mesh_verify(&io, p1, p2);
    if (out) {
        *out = l;
    }
    return ok;
}

static void test_mesh(void)
{
    static const uint32_t pats[] = {0x00000000u, 0xffffffffu, 0xa5c3e17bu, 0x12345678u};
    for (size_t i = 0; i < sizeof(pats) / sizeof(pats[0]); i++) {
        uint32_t p = pats[i];
        fake_line_t l;
        CHECK(mesh_run(LINE_INTACT, p, ~p, 0, 0, &l));
        CHECK(l.reads == 34);              /* no retry needed */
        CHECK(l.out == 0 && l.pull == 0);  /* left quiet */
        /* An open line or one tied to a rail fails even for all-0 / all-1 patterns. */
        CHECK(!mesh_run(LINE_OPEN, p, ~p, 0, 0, NULL));
        CHECK(!mesh_run(LINE_GND, p, ~p, 0, 0, NULL));
        CHECK(!mesh_run(LINE_VCC, p, ~p, 0, 0, NULL));
        CHECK(mesh_run(LINE_OPEN, p, ~p, 0, 0, &l) == 0 && l.reads == 68); /* constant time */
    }
    /* A recorded pattern does not match fresh random bits ... */
    CHECK(!mesh_run(LINE_REPLAY, 0x9e3779b9u, 0x7f4a7c15u, 0x12345678u, 0, NULL));
    /* ... but would match the very same bits (why the pattern must be random every time). */
    CHECK(mesh_run(LINE_REPLAY, 0x12345678u, 0x12345678u, 0x12345678u, 0, NULL));
    /* One glitched read is retried; a fault in both passes is a tamper event. */
    CHECK(mesh_run(LINE_GLITCH_ONCE, 0x0f0f0f0fu, 0xf0f0f0f0u, 0, 1, NULL));
    CHECK(!mesh_run(LINE_GLITCH_ONCE, 0x0f0f0f0fu, 0xf0f0f0f0u, 0, 35, NULL));
}

/* A locked-down release board (as the former ESP32-H2 devkit, hardware-tests.md C30e): every release flag. */
static pc_efuse_view_t locked_view(void)
{
    pc_efuse_view_t e = {
        .secure_boot_en = true,
        .crypt_cnt_set = 3,
        .crypt_cnt_width = 3,
        .wr_dis_crypt_cnt = true,
        .dis_download_manual_encrypt = true,
        .dis_pad_jtag = true,
        .dis_usb_jtag = true,
        .soft_dis_jtag_set = 3,
        .dis_download_mode = true,
        .efuse_identity = true,
    };
    return e;
}

static void test_security_flags(void)
{
    const uint16_t release = PC_STATE_FLAG_SECURE_BOOT | PC_STATE_FLAG_FLASH_ENCRYPTION | PC_STATE_FLAG_JTAG_DISABLED |
                             PC_STATE_FLAG_SECURE_DOWNLOAD | PC_STATE_FLAG_EFUSE_IDENTITY;
    pc_efuse_view_t e = locked_view();
    CHECK(pc_security_flags(&e) == release);
    e.tamper_marker = true;
    CHECK(pc_security_flags(&e) == (release | PC_STATE_FLAG_TAMPER_MARKER));

    pc_efuse_view_t blank = {.crypt_cnt_width = 3};
    CHECK(pc_security_flags(&blank) == 0);

    /* flash encryption: development (odd count), counter not write-protected, ROM encryption
     * open, or an odd write-protected counter (ESP-IDF calls that release) are not release */
    e = locked_view();
    e.crypt_cnt_set = 1;
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_FLASH_ENCRYPTION));
    e = locked_view();
    e.wr_dis_crypt_cnt = false;
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_FLASH_ENCRYPTION));
    e = locked_view();
    e.dis_download_manual_encrypt = false;
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_FLASH_ENCRYPTION));
    e = locked_view();
    e.crypt_cnt_width = 0;
    e.crypt_cnt_set = 0;
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_FLASH_ENCRYPTION));

    /* JTAG: both hard disables and an odd soft-disable count */
    e = locked_view();
    e.dis_usb_jtag = false;
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_JTAG_DISABLED));
    e = locked_view();
    e.dis_pad_jtag = false;
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_JTAG_DISABLED));
    e = locked_view();
    e.soft_dis_jtag_set = 2; /* even: re-enabled */
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_JTAG_DISABLED));
    e.soft_dis_jtag_set = 1;
    CHECK(pc_security_flags(&e) & PC_STATE_FLAG_JTAG_DISABLED);

    /* download mode: disabled or secure download */
    e = locked_view();
    e.dis_download_mode = false;
    CHECK(!(pc_security_flags(&e) & PC_STATE_FLAG_SECURE_DOWNLOAD));
    e.enable_security_download = true;
    CHECK(pc_security_flags(&e) & PC_STATE_FLAG_SECURE_DOWNLOAD);

    /* each flag only from its own eFuses */
    e = locked_view();
    e.secure_boot_en = false;
    CHECK(pc_security_flags(&e) == (release & ~PC_STATE_FLAG_SECURE_BOOT));
    e = locked_view();
    e.efuse_identity = false;
    CHECK(pc_security_flags(&e) == (release & ~PC_STATE_FLAG_EFUSE_IDENTITY));
}

/* A fresh C5 at its first secure boot, as the release policy sees it. */
static pc_harden_view_t fresh_c5(void)
{
    pc_harden_view_t v = {.secure_boot_en = true, .flash_enc_on = true, .sca_supported = true,
                          .recovery_supported = true, .arb_supported = true};
    return v;
}

static const pc_harden_policy_t RELEASE = {.dpa_level = 3, .xts_pseudo_level = 3, .recovery_sector = 0x3F0,
                                           .anti_rollback = true};

static void test_harden(void)
{
    pc_harden_plan_t p;
    pc_harden_view_t v = fresh_c5();

    /* first secure boot: all side-channel values, then the lock; recovery setup, no
     * anti-rollback yet (no recovery bootloader before this boot) */
    pc_harden_decide(&v, &RELEASE, &p);
    CHECK(p.sca_burn && p.dpa_level == 3 && p.xts_pseudo_level == 3 && p.xts_clk && p.ecc_const_time);
    CHECK(p.sca_lock);
    CHECK(p.recovery_setup && p.recovery_sector == 0x3F0);
    CHECK(!p.arb_enable && p.arb_version == 0);

    /* the bootloader already burnt pseudo rounds HIGH: not again */
    v.xts_pseudo_level = 3;
    pc_harden_decide(&v, &RELEASE, &p);
    CHECK(p.xts_pseudo_level == 0 && p.dpa_level == 3);

    /* next boot: side channel done and locked, recovery in place: anti-rollback */
    v.dpa_level = 3;
    v.xts_clk = v.ecc_const_time = v.sca_locked = true;
    v.recovery_sector = 0x3F0;
    pc_harden_decide(&v, &RELEASE, &p);
    CHECK(!p.sca_burn && !p.sca_lock && !p.recovery_setup);
    CHECK(p.arb_enable && p.arb_version == 0);

    /* anti-rollback on; a bootloader with secure version 2 runs: raise to 2, never above */
    v.arb_en = true;
    v.running_bl_version = 2;
    pc_harden_decide(&v, &RELEASE, &p);
    CHECK(!p.arb_enable && p.arb_version == 2);
    v.arb_efuse_version = 2;
    pc_harden_decide(&v, &RELEASE, &p);
    CHECK(p.arb_version == 0);
    CHECK(pc_harden_bootloader_ok(&v, 2) && pc_harden_bootloader_ok(&v, 3) && !pc_harden_bootloader_ok(&v, 1));

    /* a locked group with values off (this devkit): left alone */
    pc_harden_view_t dev = fresh_c5();
    dev.sca_locked = true;
    pc_harden_decide(&dev, &RELEASE, &p);
    CHECK(!p.sca_burn && !p.sca_lock);

    /* without Secure Boot nothing is ever burnt */
    pc_harden_view_t open = fresh_c5();
    open.secure_boot_en = false;
    pc_harden_decide(&open, &RELEASE, &p);
    CHECK(!p.sca_burn && !p.sca_lock && !p.recovery_setup && !p.arb_enable && p.arb_version == 0);

    /* without flash encryption: no pseudo rounds */
    pc_harden_view_t nofe = fresh_c5();
    nofe.flash_enc_on = false;
    pc_harden_decide(&nofe, &RELEASE, &p);
    CHECK(p.xts_pseudo_level == 0 && p.dpa_level == 3);

    /* recovery disabled (0xFFF) or set elsewhere: not touched; anti-rollback only with a
     * usable recovery bootloader */
    pc_harden_view_t dis = fresh_c5();
    dis.recovery_sector = PC_RECOVERY_SECTOR_DISABLED;
    pc_harden_decide(&dis, &RELEASE, &p);
    CHECK(!p.recovery_setup && !p.arb_enable);
    dis.recovery_sector = 0x200;
    pc_harden_decide(&dis, &RELEASE, &p);
    CHECK(!p.recovery_setup && p.arb_enable);

    /* a chip or build without these features: nothing */
    pc_harden_view_t bare = {.secure_boot_en = true, .flash_enc_on = true};
    pc_harden_decide(&bare, &RELEASE, &p);
    CHECK(!p.sca_burn && !p.sca_lock && !p.recovery_setup && !p.arb_enable);
    CHECK(pc_harden_bootloader_ok(&bare, 0));

    /* partly set values: only the missing bits, levels never lowered */
    pc_harden_view_t part = fresh_c5();
    part.dpa_level = 1;
    part.xts_clk = true;
    pc_harden_policy_t low = RELEASE;
    low.dpa_level = 0;
    pc_harden_decide(&part, &low, &p);
    CHECK(p.dpa_level == 0 && !p.xts_clk && p.ecc_const_time && p.sca_lock);

    /* thermometer code */
    CHECK(pc_arb_bits(0) == 0x0 && pc_arb_bits(1) == 0x1 && pc_arb_bits(2) == 0x3 && pc_arb_bits(4) == 0xF);
    CHECK(pc_arb_bits(9) == 0xF);
    CHECK(pc_arb_version(0x0) == 0 && pc_arb_version(0x3) == 2 && pc_arb_version(0xF) == 4);
    CHECK(pc_arb_version(0x4) == 3); /* invalid pattern: fail closed (highest bit) */
}

/* C45: fast wake, ROM messages, secure download mode, JTAG */
static void test_harden_c45(void)
{
    pc_harden_plan_t p;
    pc_harden_view_t v = fresh_c5();
    v.fast_wake_supported = true;
    pc_harden_policy_t none = RELEASE;
    pc_harden_decide(&v, &none, &p);
    CHECK(!p.no_fast_wake && !p.usb_rom_print_off && !p.uart_print_off && !p.secure_download && !p.usb_jtag_off &&
          !p.pad_jtag_off);

    /* release: fast wake off, ROM messages off; download mode is off already (bootloader) */
    pc_harden_policy_t rel = RELEASE;
    rel.no_fast_wake = rel.rom_print_off = true;
    v.download_off = true;
    pc_harden_decide(&v, &rel, &p);
    CHECK(p.no_fast_wake && p.usb_rom_print_off && p.uart_print_off && !p.secure_download);
    v.fast_wake_disabled = v.usb_rom_print_off = true;
    v.uart_print = 3;
    pc_harden_decide(&v, &rel, &p);
    CHECK(!p.no_fast_wake && !p.usb_rom_print_off && !p.uart_print_off);
    v.uart_print = 1; /* "on when GPIO low": not off yet */
    pc_harden_decide(&v, &rel, &p);
    CHECK(p.uart_print_off);

    /* a chip without fast wake in its ROM: nothing */
    pc_harden_view_t old = fresh_c5();
    pc_harden_decide(&old, &rel, &p);
    CHECK(!p.no_fast_wake);

    /* locked development: secure download only while download mode is fully open */
    pc_harden_policy_t lock = RELEASE;
    lock.no_fast_wake = lock.secure_download = lock.jtag_off = true;
    pc_harden_view_t d = fresh_c5();
    d.fast_wake_supported = true;
    pc_harden_decide(&d, &lock, &p);
    CHECK(p.secure_download && p.no_fast_wake && !p.usb_rom_print_off);
    d.secure_download = true;
    pc_harden_decide(&d, &lock, &p);
    CHECK(!p.secure_download);

    /* JTAG: USB and pad JTAG off for good, only what is still on */
    CHECK(p.usb_jtag_off && p.pad_jtag_off);
    d.usb_jtag_off = true;
    pc_harden_decide(&d, &lock, &p);
    CHECK(!p.usb_jtag_off && p.pad_jtag_off);
    d.pad_jtag_off = true;
    pc_harden_decide(&d, &lock, &p);
    CHECK(!p.usb_jtag_off && !p.pad_jtag_off);

    /* without Secure Boot: never */
    d.secure_boot_en = false;
    d.secure_download = d.pad_jtag_off = false;
    pc_harden_decide(&d, &lock, &p);
    CHECK(pc_harden_plan_empty(&p));
}

/* C46: the TEE signs with IK only for the subject key it expects */
static void test_tbs(void)
{
    uint8_t pub[PC_TBS_PUB_LEN];
    CHECK(pc_tbs_subject_p256(TBS_EK, sizeof(TBS_EK), pub));
    CHECK(memcmp(pub, TBS_EK_POINT, sizeof(pub)) == 0);
    const uint8_t *name;
    size_t name_len;
    CHECK(pc_tbs_subject_p256_name(TBS_EK, sizeof(TBS_EK), pub, &name, &name_len));
    CHECK(name > TBS_EK && name + name_len <= TBS_EK + sizeof(TBS_EK) && name[0] == 0x30);
    CHECK(pc_tbs_name_cn_starts(name, name_len, "panicor epoch "));
    CHECK(pc_tbs_name_cn_starts(name, name_len, "panicor epoch 0011223344556677"));
    CHECK(!pc_tbs_name_cn_starts(name, name_len, "panicor attestation "));
    CHECK(!pc_tbs_name_cn_starts(name, name_len, "panicor epoch 00112233445566778")); /* longer than the CN */
    CHECK(pc_tbs_name_cn_starts(name, name_len, "panicor")); /* the CN starts with it (O=panicor is no CN) */
    CHECK(!pc_tbs_name_cn_starts(name, name_len - 1, "panicor epoch "));                /* truncated */
    CHECK(!pc_tbs_name_cn_starts(NULL, 0, "panicor epoch "));
    CHECK(pc_tbs_subject_p256_name(TBS_TWO_CN, sizeof(TBS_TWO_CN), pub, &name, &name_len));
    CHECK(!pc_tbs_name_cn_starts(name, name_len, "panicor epoch "));       /* second CN differs */
    CHECK(!pc_tbs_name_cn_starts(name, name_len, "panicor attestation "));
    CHECK(!pc_tbs_subject_p256(TBS_SHA384, sizeof(TBS_SHA384), pub));         /* other signature algorithm */
    CHECK(!pc_tbs_subject_p256(TBS_P384_SUBJECT, sizeof(TBS_P384_SUBJECT), pub)); /* not a P-256 key */
    CHECK(!pc_tbs_subject_p256(TBS_EK, sizeof(TBS_EK) - 1, pub));              /* truncated */
    CHECK(!pc_tbs_subject_p256(NULL, 0, pub));
    uint8_t longer[sizeof(TBS_EK) + 1];
    memcpy(longer, TBS_EK, sizeof(TBS_EK));
    longer[sizeof(TBS_EK)] = 0;
    CHECK(!pc_tbs_subject_p256(longer, sizeof(longer), pub)); /* trailing bytes */
    /* every single-byte change of the header bytes and lengths: never a read past the
     * buffer (ASan); a change in the subject key's point gives another point */
    uint8_t m[sizeof(TBS_EK)];
    for (size_t i = 0; i < sizeof(m); i++) {
        for (unsigned bit = 0; bit < 8; bit++) {
            memcpy(m, TBS_EK, sizeof(m));
            m[i] ^= (uint8_t)(1u << bit);
            (void)pc_tbs_subject_p256(m, sizeof(m), pub);
        }
    }
    const uint8_t *at = memmem(TBS_EK, sizeof(TBS_EK), TBS_EK_POINT, sizeof(TBS_EK_POINT));
    CHECK(at != NULL);
    if (at != NULL) {
        memcpy(m, TBS_EK, sizeof(m));
        m[(size_t)(at - TBS_EK) + 10] ^= 1;
        CHECK(pc_tbs_subject_p256(m, sizeof(m), pub) && memcmp(pub, TBS_EK_POINT, sizeof(pub)) != 0);
    }
}

static void test_fw_build(void)
{
    CHECK(pc_fw_build("1.0.0+412.g6123263", 32) == 412);
    CHECK(pc_fw_build("1.0.0+412.g6123263-dirty", 32) == 412);
    CHECK(pc_fw_build("6123263", 32) == 0);          /* before C44: build 0 */
    CHECK(pc_fw_build("6bbdb7d-dirty", 32) == 0);
    CHECK(pc_fw_build("1.0.0+", 32) == 0);
    CHECK(pc_fw_build("1.0.0+99999999999", 32) == 0); /* does not fit: 0 */
    char raw[8] = {'1', '+', '7', '7', '7', '7', '7', '7'}; /* not terminated */
    CHECK(pc_fw_build(raw, 4) == 77);
    CHECK(pc_fw_update_allowed(412, 413) && pc_fw_update_allowed(412, 412));
    CHECK(!pc_fw_update_allowed(412, 411) && !pc_fw_update_allowed(1, 0));
}

int main(void)
{
    test_link_vectors();
    test_link_resync();
    test_messages();
    test_update_messages();
    test_log_message();
    test_attest_messages();
    test_update_begin_tee();
    test_update_mode_frozen();
    test_config_validation();
    test_detect_quiet_and_debounce();
    test_detect_accel();
    test_detect_motion_during_baseline();
    test_detect_slow_tilt();
    test_detect_magnetic();
    test_detect_heading();
    test_detect_quat_sign();
    test_detect_fault();
    test_detect_nan();
    test_sh2();
    test_mesh();
    test_security_flags();
    test_harden();
    test_harden_c45();
    test_tbs();
    test_fw_build();
    printf("%d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
