#include "session.h"

#include "attest.h"
#include "tamper.h"
#include "update.h"

#include <stdatomic.h>
#include <string.h>

#include "challenge.h"
#include "hostlog.h"
#include "epoch.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "secinfo.h"
#include "mbedtls/platform_util.h"
#include "mbedtls/net_sockets.h"
#include "mbedtls/ssl.h"
#include "mbedtls/x509_crt.h"
#include "pc_app.h"
#include "pcrypto.h"
#include "sensor.h"
#include "store.h"
#include "usb_link.h"
#include "version.h"

static const char *TAG = "session";

#define HANDSHAKE_MS 5000
#define CONFIG_WAIT_MS 5000
#define HANGUP_WAIT_MS 5000
#define SEND_TIMEOUT_MS 1000
/* An update session ends when the host sends nothing for this long. */
#define UPDATE_IDLE_MS 10000

static const int CIPHERSUITES[] = {
    MBEDTLS_TLS1_3_AES_128_GCM_SHA256,
    MBEDTLS_TLS1_3_CHACHA20_POLY1305_SHA256,
    0,
};
static const uint16_t GROUPS[] = {
    MBEDTLS_SSL_IANA_TLS_GROUP_X25519,
    MBEDTLS_SSL_IANA_TLS_GROUP_NONE,
};
static const uint16_t SIG_ALGS[] = {
    MBEDTLS_TLS1_3_SIG_ECDSA_SECP256R1_SHA256,
    MBEDTLS_TLS1_3_SIG_NONE,
};

/* BIO state: the TLS payload of the current link frame, consumed by mbedtls. */
typedef enum { END_NONE, END_HELLO, END_HANGUP, END_PROTOCOL } end_reason_t;

static struct {
    TickType_t deadline;
    const pc_frame_t *frame;
    size_t off;
    end_reason_t end;
    pc_frame_t hello;
} s_bio;

static atomic_bool s_latched;

static uint8_t s_host_pin[STORE_PIN_LEN];
/* Without a provisioned project CA the host certificate is trusted by its pin alone. */
static bool s_have_ca;

void session_notify_latch(void)
{
    atomic_store(&s_latched, true);
    usb_link_wake();
}

const pc_frame_t *session_pending_hello(void)
{
    return &s_bio.hello;
}

static int bio_send(void *ctx, const unsigned char *buf, size_t len)
{
    (void)ctx;
    size_t n = len > PC_LINK_MAX_PAYLOAD ? PC_LINK_MAX_PAYLOAD : len;
    if (usb_link_send(PC_KIND_TLS, buf, n, pdMS_TO_TICKS(SEND_TIMEOUT_MS)) != ESP_OK) {
        s_bio.end = END_HANGUP;
        return MBEDTLS_ERR_NET_SEND_FAILED;
    }
    return (int)n;
}

/* Returns TLS bytes, MBEDTLS_ERR_SSL_TIMEOUT at the deadline or on a wake-up (so the
 * session loop can send telemetry), or an error that ends the session. */
static int bio_recv_timeout(void *ctx, unsigned char *buf, size_t len, uint32_t timeout_ms)
{
    (void)ctx;
    (void)timeout_ms; /* s_bio.deadline is used instead */
    while (!s_bio.frame || s_bio.off == s_bio.frame->len) {
        s_bio.frame = NULL;
        const pc_frame_t *f;
        switch (usb_link_recv(s_bio.deadline, &f)) {
        case USB_LINK_FRAME:
            break;
        case USB_LINK_TIMEOUT:
        case USB_LINK_WOKEN:
            return MBEDTLS_ERR_SSL_TIMEOUT;
        case USB_LINK_HANGUP:
        default:
            s_bio.end = END_HANGUP;
            return MBEDTLS_ERR_NET_CONN_RESET;
        }
        if (f->kind == PC_KIND_HELLO) {
            memcpy(&s_bio.hello, f, sizeof(*f));
            s_bio.end = END_HELLO;
            return MBEDTLS_ERR_NET_CONN_RESET;
        }
        if (f->kind != PC_KIND_TLS) {
            s_bio.end = END_PROTOCOL;
            return MBEDTLS_ERR_NET_CONN_RESET;
        }
        s_bio.frame = f;
        s_bio.off = 0;
    }
    size_t n = s_bio.frame->len - s_bio.off;
    if (n > len) {
        n = len;
    }
    memcpy(buf, s_bio.frame->payload + s_bio.off, n);
    s_bio.off += n;
    return (int)n;
}

/* With a CA, chain verification is done by mbedTLS against it; in every case the leaf must be
 * exactly the pinned host certificate (checked again after the handshake, see pin_ok). */
static int verify_cb(void *ctx, mbedtls_x509_crt *crt, int depth, uint32_t *flags)
{
    (void)ctx;
    if (depth != 0) {
        return 0;
    }
    if (*flags && s_have_ca) {
        ESP_LOGW(TAG, "host certificate chain rejected (flags 0x%lx)", (unsigned long)*flags);
    }
    uint8_t h[32];
    if (pc_sha256(crt->raw.p, crt->raw.len, h) != ESP_OK || memcmp(h, s_host_pin, sizeof(h)) != 0) {
        ESP_LOGW(TAG, "host certificate is not the pinned one");
        *flags |= MBEDTLS_X509_BADCERT_NOT_TRUSTED;
    }
    return 0;
}

static void set_deadline_ms(uint32_t ms)
{
    s_bio.deadline = xTaskGetTickCount() + pdMS_TO_TICKS(ms);
}

typedef struct {
    mbedtls_ssl_context ssl;
    mbedtls_ssl_config conf;
    mbedtls_x509_crt cert;
    mbedtls_x509_crt ca;
    mbedtls_pk_context key;
} tls_t;

/* Own chain [EK, IK] with the epoch key (PLAN.md C14); the project CA if provisioned. */
static int load_identity(tls_t *t)
{
    static uint8_t der[STORE_CERT_MAX];
    size_t len;
    if (epoch_tls_identity(&t->cert, &t->key) != ESP_OK || store_get_host_pin(s_host_pin) != ESP_OK) {
        return -1;
    }
    s_have_ca = store_get_blob(STORE_CA, der, sizeof(der), &len) == ESP_OK;
    if (s_have_ca && mbedtls_x509_crt_parse_der(&t->ca, der, len) != 0) {
        return -1;
    }
    return 0;
}

/* After the handshake: the client proved possession of the key of the certificate it sent
 * (CertificateVerify); it must be the pinned one. Without a CA, "not trusted" is the only
 * verification result that is accepted. */
static bool pin_ok(tls_t *t)
{
    const mbedtls_x509_crt *peer = mbedtls_ssl_get_peer_cert(&t->ssl);
    uint8_t h[32];
    if (!peer || pc_sha256(peer->raw.p, peer->raw.len, h) != ESP_OK || memcmp(h, s_host_pin, sizeof(h)) != 0) {
        return false;
    }
    uint32_t flags = mbedtls_ssl_get_verify_result(&t->ssl);
    return s_have_ca ? flags == 0 : (flags & ~(uint32_t)MBEDTLS_X509_BADCERT_NOT_TRUSTED) == 0;
}

static int setup(tls_t *t)
{
    int r = load_identity(t);
    if (r != 0) {
        ESP_LOGE(TAG, "identity incomplete");
        return r;
    }
    mbedtls_ssl_config *c = &t->conf;
    r = mbedtls_ssl_config_defaults(c, MBEDTLS_SSL_IS_SERVER, MBEDTLS_SSL_TRANSPORT_STREAM, MBEDTLS_SSL_PRESET_DEFAULT);
    if (r != 0) {
        return r;
    }
    mbedtls_ssl_conf_min_tls_version(c, MBEDTLS_SSL_VERSION_TLS1_3);
    mbedtls_ssl_conf_max_tls_version(c, MBEDTLS_SSL_VERSION_TLS1_3);
    mbedtls_ssl_conf_tls13_key_exchange_modes(c, MBEDTLS_SSL_TLS1_3_KEY_EXCHANGE_MODE_EPHEMERAL);
    mbedtls_ssl_conf_ciphersuites(c, CIPHERSUITES);
    mbedtls_ssl_conf_groups(c, GROUPS);
    mbedtls_ssl_conf_sig_algs(c, SIG_ALGS);
    if (s_have_ca) {
        mbedtls_ssl_conf_authmode(c, MBEDTLS_SSL_VERIFY_REQUIRED);
        mbedtls_ssl_conf_ca_chain(c, &t->ca, NULL);
    } else {
        /* REQUIRED without a CA chain would abort before any pin check; the pin is enforced
         * by pin_ok() right after the handshake instead. */
        mbedtls_ssl_conf_authmode(c, MBEDTLS_SSL_VERIFY_OPTIONAL);
    }
    mbedtls_ssl_conf_verify(c, verify_cb, NULL);
#if defined(MBEDTLS_SSL_SESSION_TICKETS)
    mbedtls_ssl_conf_new_session_tickets(c, 0);
#endif
    r = mbedtls_ssl_conf_own_cert(c, &t->cert, &t->key);
    if (r != 0) {
        return r;
    }
    r = mbedtls_ssl_setup(&t->ssl, c);
    if (r != 0) {
        return r;
    }
    mbedtls_ssl_set_bio(&t->ssl, NULL, bio_send, NULL, bio_recv_timeout);
    return 0;
}

static int write_all(tls_t *t, const uint8_t *b, size_t n)
{
    while (n) {
        int r = mbedtls_ssl_write(&t->ssl, b, n);
        if (r < 0) {
            return r;
        }
        b += r;
        n -= (size_t)r;
    }
    return 0;
}

/* ATTEST_REQUEST (protocol v12, PLAN.md C46): one chunk of the attestation bundle,
 * before CONFIG only: the sensor is not running yet (token generation keeps the scheduler
 * suspended while the TEE hashes the images). */
static int send_attest(tls_t *t, const uint8_t nonce[PC_ATTEST_NONCE_LEN], uint16_t offset)
{
    uint8_t data[PC_ATTEST_CHUNK], msg[2 + PC_ATTEST_DATA_LEN];
    size_t len;
    uint16_t total;
    uint8_t st = attest_chunk(nonce, offset, data, &len, &total);
    return write_all(t, msg, pc_msg_attest_data(st, total, offset, data, len, msg));
}

/* The next host message. A session takes only CONFIG; the update mode (docs/protocol.md
 * "Update mode", frozen) UPDATE_QUERY, UPDATE_CONFIRM and UPDATE_BEGIN. */
static int read_first(tls_t *t, pc_host_msg_t *m, pc_msg_rx_result_t *kind, bool update_mode)
{
    pc_msg_rx_t rx;
    pc_msg_rx_init(&rx);
    set_deadline_ms(update_mode ? UPDATE_IDLE_MS : CONFIG_WAIT_MS);
    uint8_t buf[64];
    for (;;) {
        int r = mbedtls_ssl_read(&t->ssl, buf, sizeof(buf));
        if (r == MBEDTLS_ERR_SSL_TIMEOUT) {
            if ((int32_t)(s_bio.deadline - xTaskGetTickCount()) <= 0) {
                return r;
            }
            continue; /* woken by the sensor; not relevant yet */
        }
        if (r <= 0) {
            return r == 0 ? MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY : r;
        }
        size_t used;
        pc_msg_rx_result_t res = pc_msg_rx_push(&rx, buf, (size_t)r, &used, m);
        if (res == PC_MSG_RX_MORE) {
            continue;
        }
        if (!update_mode && res == PC_MSG_RX_ATTEST_REQUEST && used == (size_t)r) {
            int w = send_attest(t, m->attest.nonce, m->attest.offset);
            if (w != 0) {
                return w;
            }
            set_deadline_ms(CONFIG_WAIT_MS); /* CONFIG may follow the attestation */
            continue;
        }
        bool ok = update_mode ? (res == PC_MSG_RX_UPDATE_QUERY || res == PC_MSG_RX_UPDATE_CONFIRM ||
                                 res == PC_MSG_RX_UPDATE_BEGIN || res == PC_MSG_RX_UPDATE_BEGIN_BOOTLOADER ||
                                 res == PC_MSG_RX_UPDATE_BEGIN_TEE)
                              : res == PC_MSG_RX_CONFIG;
        if (!ok || used != (size_t)r) {
            return MBEDTLS_ERR_SSL_BAD_INPUT_DATA;
        }
        *kind = res;
        return 0;
    }
}

/* Keep the transport until the host hangs up, so the last message is not lost. */
static void wait_hangup(tls_t *t)
{
    uint8_t b[16];
    set_deadline_ms(HANGUP_WAIT_MS);
    while (mbedtls_ssl_read(&t->ssl, b, sizeof(b)) == MBEDTLS_ERR_SSL_TIMEOUT &&
           (int32_t)(s_bio.deadline - xTaskGetTickCount()) > 0) {
    }
}

static int send_update_ack(tls_t *t, uint8_t stage, uint8_t status)
{
    uint8_t msg[2 + PC_UPDATE_ACK_LEN];
    return write_all(t, msg, pc_msg_update_ack(stage, status, update_written(), msg));
}

/* An update session (docs/protocol.md "Firmware update"): BEGIN was read; DATA chunks in
 * order, each answered, then END. Returns 0 only when the new image is set to boot. */
static int serve_update(tls_t *t, const pc_update_begin_t *begin, pc_msg_rx_result_t kind)
{
    uint8_t st = tamper_detected()                         ? PC_UPDATE_TAMPERED
                 : kind == PC_MSG_RX_UPDATE_BEGIN_BOOTLOADER ? update_begin_bootloader(begin)
                 : kind == PC_MSG_RX_UPDATE_BEGIN_TEE        ? update_begin_tee(begin)
                                                             : update_begin(begin);
    int r = send_update_ack(t, PC_UPDATE_STAGE_BEGIN, st);
    if (r != 0 || st != PC_UPDATE_OK) {
        update_abort();
        if (r == 0) {
            wait_hangup(t);
        }
        return r != 0 ? r : -1;
    }
    pc_msg_rx_t rx;
    pc_msg_rx_init(&rx);
    static pc_host_msg_t m; /* 300 bytes: not on the link task's stack */
    uint8_t b[128];
    for (;;) {
        set_deadline_ms(UPDATE_IDLE_MS);
        r = mbedtls_ssl_read(&t->ssl, b, sizeof(b));
        if (r == MBEDTLS_ERR_SSL_TIMEOUT) {
            if ((int32_t)(s_bio.deadline - xTaskGetTickCount()) <= 0) {
                break;
            }
            continue;
        }
        if (r <= 0) {
            r = r == 0 ? MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY : r;
            break;
        }
        const uint8_t *p = b;
        size_t n = (size_t)r;
        r = 0;
        while (n > 0 && r == 0) {
            size_t used;
            pc_msg_rx_result_t res = pc_msg_rx_push(&rx, p, n, &used, &m);
            p += used;
            n -= used;
            if (res == PC_MSG_RX_MORE) {
                continue;
            }
            if (res == PC_MSG_RX_UPDATE_DATA) {
                uint32_t sector = update_written() / 4096;
                st = update_write(m.data.offset, m.data.data, m.data.len);
                r = send_update_ack(t, PC_UPDATE_STAGE_DATA, st);
                if (update_written() / 4096 != sector) {
                    /* A steady stream of chunks plus the sector erases would keep the idle task
                     * from running until the task watchdog fires: one tick per 4 KB. */
                    vTaskDelay(1);
                }
            } else if (res == PC_MSG_RX_UPDATE_END && n == 0) {
                st = update_finish();
                r = send_update_ack(t, PC_UPDATE_STAGE_END, st);
                if (r == 0 && st == PC_UPDATE_OK) {
                    return 0;
                }
            } else {
                r = MBEDTLS_ERR_SSL_UNEXPECTED_MESSAGE;
                st = PC_UPDATE_NOT_NOW;
            }
            if (r == 0 && st != PC_UPDATE_OK) {
                wait_hangup(t);
                r = -1;
            }
        }
        if (r != 0) {
            break;
        }
    }
    update_abort();
    return r != 0 ? r : MBEDTLS_ERR_SSL_TIMEOUT;
}

static int send_telemetry(tls_t *t, uint32_t seq)
{
    pc_telemetry_t tel = {0};
    sensor_snapshot(&tel);
    tel.seq = seq;
    tel.uptime_ms = (uint32_t)(esp_timer_get_time() / 1000);
    uint8_t msg[2 + PC_TELEMETRY_LEN];
    size_t n = pc_msg_telemetry(&tel, msg);
    return write_all(t, msg, n);
}

/* Count the session at CONFIG (PLAN.md C17): chain = SHA-256(chain || nonce || boot u32 LE).
 * Fills the STATUS fields with the state before this session; one NVS write. */
static int count_session(const uint8_t nonce[PC_NONCE_LEN], pc_status_t *st)
{
    store_session_t ss;
    if (store_get_session(&ss) != ESP_OK) {
        return MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    }
    memcpy(st->chain_before, ss.chain, PC_CHAIN_LEN);
    memcpy(st->recent_boots, ss.boots, sizeof(st->recent_boots));
    uint8_t boot[4] = {(uint8_t)st->boot_count, (uint8_t)(st->boot_count >> 8), (uint8_t)(st->boot_count >> 16),
                       (uint8_t)(st->boot_count >> 24)};
    psa_hash_operation_t h = PSA_HASH_OPERATION_INIT;
    size_t hlen = 0;
    int r = psa_hash_setup(&h, PSA_ALG_SHA_256) == PSA_SUCCESS && psa_hash_update(&h, ss.chain, PC_CHAIN_LEN) == PSA_SUCCESS &&
                    psa_hash_update(&h, nonce, PC_NONCE_LEN) == PSA_SUCCESS &&
                    psa_hash_update(&h, boot, sizeof(boot)) == PSA_SUCCESS &&
                    psa_hash_finish(&h, ss.chain, PC_CHAIN_LEN, &hlen) == PSA_SUCCESS
                ? 0
                : -1;
    psa_hash_abort(&h);
    if (r != 0 || ss.count == UINT32_MAX) {
        return MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    }
    ss.count++;
    memmove(ss.boots, ss.boots + 1, sizeof(ss.boots) - sizeof(ss.boots[0]));
    ss.boots[STORE_RECENT_BOOTS - 1] = st->boot_count;
    if (store_set_session(&ss) != ESP_OK) {
        return MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    }
    st->session_count = ss.count;
    ESP_LOGI(TAG, "session %lu (boot %lu)", (unsigned long)ss.count, (unsigned long)st->boot_count);
    return 0;
}

/* After CONFIG the host only sends CHALLENGE; returns 0, or an error that ends the session. */
static int handle_host_data(pc_msg_rx_t *rx, const uint8_t *b, size_t n)
{
    while (n > 0) {
        size_t used;
        pc_host_msg_t m;
        pc_msg_rx_result_t res = pc_msg_rx_push(rx, b, n, &used, &m);
        /* Only CHALLENGE (one at a time); anything else - a second CONFIG, an update message,
         * garbage - ends the session. */
        if (res == PC_MSG_RX_CHALLENGE) {
            if (!challenge_submit(m.challenge)) {
                return MBEDTLS_ERR_SSL_UNEXPECTED_MESSAGE;
            }
        } else if (res != PC_MSG_RX_MORE) {
            return MBEDTLS_ERR_SSL_UNEXPECTED_MESSAGE;
        }
        b += used;
        n -= used;
    }
    return 0;
}

static int send_response(tls_t *t)
{
    uint8_t sig[PC_SIG_MAX], msg[2 + PC_RESPONSE_LEN];
    size_t len = 0;
    bool failed;
    if (!challenge_take(sig, &len, &failed)) {
        return failed ? MBEDTLS_ERR_SSL_INTERNAL_ERROR : 0;
    }
    size_t n = pc_msg_response(sig, len, msg);
    return n ? write_all(t, msg, n) : MBEDTLS_ERR_SSL_INTERNAL_ERROR;
}

static int send_update_state(tls_t *t)
{
    pc_update_state_t st;
    memset(&st, 0, sizeof(st));
    update_fill_state(&st);
    st.flags = (uint16_t)(secinfo_flags() | (st.pending ? PC_STATE_FLAG_UPDATE_PENDING : 0));
    st.boot_count = store_counter(STORE_CNT_BOOT);
    st.tamper_count = store_counter(STORE_CNT_TAMPER);
    store_session_t ss;
    if (store_get_session(&ss) != ESP_OK) {
        return MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    }
    st.session_count = ss.count;
    memcpy(st.chain, ss.chain, sizeof(st.chain));
    uint8_t msg[2 + PC_UPDATE_STATE_LEN];
    return write_all(t, msg, pc_msg_update_state(&st, msg));
}

/* Update mode (frozen since 1.0): QUERY and CONFIRM any number of times, or BEGIN, which
 * ends the session with the image written (*updated) or refused. Not counted as a session. */
static int serve_update_mode(tls_t *t, bool *updated)
{
    for (;;) {
        static pc_host_msg_t m;
        pc_msg_rx_result_t kind;
        int r = read_first(t, &m, &kind, true);
        if (r != 0) {
            return r;
        }
        if (kind == PC_MSG_RX_UPDATE_BEGIN || kind == PC_MSG_RX_UPDATE_BEGIN_BOOTLOADER ||
            kind == PC_MSG_RX_UPDATE_BEGIN_TEE) {
            r = serve_update(t, &m.begin, kind);
            *updated = r == 0;
            return r;
        }
        if (kind == PC_MSG_RX_UPDATE_QUERY) {
            r = send_update_state(t);
        } else {
            uint8_t st = PC_UPDATE_NOT_NOW;
            if (update_pending()) {
                update_session_ok();
                st = PC_UPDATE_OK;
            }
            r = send_update_ack(t, PC_UPDATE_STAGE_CONFIRM, st);
        }
        if (r != 0) {
            return r;
        }
    }
}

static int serve(tls_t *t)
{
    static pc_host_msg_t first;
    pc_msg_rx_result_t kind;
    int r = read_first(t, &first, &kind, false);
    if (r != 0) {
        return r;
    }
    pc_config_t cfg = first.config;
    uint8_t raw[PC_CONFIG_LEN];
    pc_config_encode(&cfg, raw);
    pc_status_t st = {
        .firmware = {FW_VERSION_MAJOR, FW_VERSION_MINOR, FW_VERSION_PATCH},
        .boot_count = store_counter(STORE_CNT_BOOT),
        .tamper_count = store_counter(STORE_CNT_TAMPER),
        .flags = (uint16_t)(secinfo_flags() | (update_pending() ? PC_STATE_FLAG_UPDATE_PENDING : 0)),
    };
    /* Counted before STATUS: the host expects every session with its nonce to be counted. */
    r = count_session(cfg.nonce, &st);
    if (r != 0) {
        return r;
    }
    memcpy(st.config_echo, raw, PC_CONFIG_LEN);
    if (!pc_config_valid(&cfg) || ((cfg.inputs & PC_INPUT_SWITCH) && !sensor_has_switch())) {
        st.result = PC_STATUS_INVALID_CONFIG;
    } else {
        atomic_store(&s_latched, false);
        esp_err_t err = sensor_start(&cfg);
        if (err == ESP_OK) {
            sensor_label(st.sensor_label);
        }
        st.result = err == ESP_OK                  ? PC_STATUS_OK
                    : err == ESP_ERR_INVALID_STATE ? PC_STATUS_TAMPERED
                                                   : PC_STATUS_SENSOR_NOT_READY;
    }
    uint8_t msg[2 + PC_STATUS_LEN];
    r = write_all(t, msg, pc_msg_status(&st, msg));
    if (r != 0 || st.result != PC_STATUS_OK) {
        if (r == 0) {
            wait_hangup(t);
        }
        return r != 0 ? r : -1;
    }
    /* An accepted session confirms a freshly updated image (PLAN.md C29). */
    update_session_ok();

    const TickType_t period = pdMS_TO_TICKS(1000 / cfg.frame_rate_hz) ? pdMS_TO_TICKS(1000 / cfg.frame_rate_hz) : 1;
    uint32_t seq = 0;
    TickType_t next = xTaskGetTickCount();
    bool latch_sent = false;
    pc_msg_rx_t rx;
    pc_msg_rx_init(&rx);
    for (;;) {
        r = send_response(t);
        if (r != 0) {
            return r;
        }
        bool latch_now = atomic_exchange(&s_latched, false) && !latch_sent;
        if (latch_now || (int32_t)(next - xTaskGetTickCount()) <= 0) {
            r = send_telemetry(t, seq++);
            if (r != 0) {
                return r;
            }
            latch_sent |= latch_now;
            /* One log line per telemetry frame at most: the log never pushes telemetry aside
             * (PLAN.md C31). Sessions only, never in the frozen update mode. */
            pc_log_t lg;
            if (hostlog_take(&lg)) {
                uint8_t lm[2 + PC_LOG_LEN];
                r = write_all(t, lm, pc_msg_log(&lg, lm));
                if (r != 0) {
                    return r;
                }
            }
            next += period;
            if ((int32_t)(next - xTaskGetTickCount()) <= 0) {
                next = xTaskGetTickCount() + period; /* fell behind: do not burst */
            }
        }
        /* Only CHALLENGE is expected from the host; anything else, a close or an error ends it.
         * The signer wakes this wait when a signature is ready. */
        s_bio.deadline = next;
        uint8_t b[64];
        r = mbedtls_ssl_read(&t->ssl, b, sizeof(b));
        if (r > 0) {
            r = handle_host_data(&rx, b, (size_t)r);
            if (r != 0) {
                return r;
            }
        } else if (r != MBEDTLS_ERR_SSL_TIMEOUT) {
            return r == 0 ? MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY : r;
        }
    }
}

static bool run(bool update_mode)
{
    static tls_t t;
    bool updated = false;
    memset(&s_bio, 0, sizeof(s_bio));
    mbedtls_ssl_init(&t.ssl);
    mbedtls_ssl_config_init(&t.conf);
    mbedtls_x509_crt_init(&t.cert);
    mbedtls_x509_crt_init(&t.ca);
    mbedtls_pk_init(&t.key);

    int r = setup(&t);
    if (r == 0) {
        set_deadline_ms(HANDSHAKE_MS);
        do {
            r = mbedtls_ssl_handshake(&t.ssl);
        } while (r == MBEDTLS_ERR_SSL_TIMEOUT && (int32_t)(s_bio.deadline - xTaskGetTickCount()) > 0);
        if (r == 0 && !pin_ok(&t)) {
            ESP_LOGW(TAG, "host certificate is not the pinned one");
            r = MBEDTLS_ERR_X509_CERT_VERIFY_FAILED;
        } else if (r == 0) {
            ESP_LOGI(TAG, "handshake ok, %s", mbedtls_ssl_get_ciphersuite(&t.ssl));
            if (update_mode) {
                r = serve_update_mode(&t, &updated);
            } else {
                challenge_begin(&t.key);
                r = serve(&t);
                challenge_end();
            }
        }
        if (r != 0 && s_bio.end == END_NONE && r != MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY) {
            ESP_LOGW(TAG, "session failed: -0x%04x", (unsigned)-r);
        }
    }
    sensor_stop();
    if (s_bio.end == END_NONE) {
        mbedtls_ssl_close_notify(&t.ssl);
    }
    ESP_LOGI(TAG, "session ended (%d, -0x%04x)", s_bio.end, (unsigned)-r);

    mbedtls_ssl_free(&t.ssl);
    mbedtls_ssl_config_free(&t.conf);
    mbedtls_x509_crt_free(&t.cert);
    mbedtls_x509_crt_free(&t.ca);
    mbedtls_pk_free(&t.key);
    mbedtls_platform_zeroize(&t, sizeof(t));
    if (updated) {
        /* TLS closed above; give the host a moment to read the close, then boot the image. */
        ESP_LOGW(TAG, "rebooting into the updated image");
        vTaskDelay(pdMS_TO_TICKS(300));
        update_reboot();
    }
    return s_bio.end == END_HELLO;
}

bool session_run(void)
{
    return run(false);
}

bool session_run_update(void)
{
    return run(true);
}
