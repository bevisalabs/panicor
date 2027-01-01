/* panicor firmware: link dispatcher (docs/protocol.md section 1).
 *
 * Tasks: usb_rx (usb_link.c, USB-Serial-JTAG into a stream buffer), link (this file +
 * session.c + provision.c + update_ota.c), sensor (sensor.c, BNO08x over SPI), signer
 * (challenge.c, epoch-key challenges), tamper (tamper.c, mesh check); the esp_timer task
 * runs the update's rollback timer. */
#include <string.h>

#include "board.h"
#include "esp_log.h"
#if CONFIG_PANICOR_BROWNOUT_SLEEP /* not on the linux interop target (no power_supply headers) */
#include "esp_brownout.h"
#include "esp_sleep.h"
#endif
#include "hostlog.h"
#if CONFIG_PANICOR_HARDEN_EFUSES || CONFIG_BOOTLOADER_RECOVERY_ENABLE
#include "panicor_tee.h"
#include "secfuse.h"
#endif
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "keystore.h"
#include "pc_link.h"
#include "provision.h"
#include "rng.h"
#include "sensor.h"
#include "tamper.h"
#include "challenge.h"
#include "session.h"
#include "store.h"
#include "update.h"
#include "usb_link.h"

static const char *TAG = "panicor";

#define PROV_IDLE_MS 10000
#define ACK_TIMEOUT_MS 1000

static void led(bool on)
{
#ifdef BOARD_LED
    gpio_set_level(BOARD_LED, on);
#else
    (void)on;
#endif
}

static esp_err_t send_ack(uint8_t version, uint8_t mode, uint8_t status)
{
    const uint8_t ack[3] = {version, mode, status};
    return usb_link_send(PC_KIND_HELLO_ACK, ack, sizeof(ack), pdMS_TO_TICKS(ACK_TIMEOUT_MS));
}

/* Provisioning mode. Returns a HELLO frame if one ended it, else NULL. */
static const pc_frame_t *provisioning(void)
{
    static pc_frame_t hello;
    for (;;) {
        const pc_frame_t *f;
        usb_link_result_t r = usb_link_recv(xTaskGetTickCount() + pdMS_TO_TICKS(PROV_IDLE_MS), &f);
        if (r == USB_LINK_WOKEN) {
            continue;
        }
        if (r != USB_LINK_FRAME) {
            return NULL;
        }
        if (f->kind == PC_KIND_HELLO) {
            memcpy(&hello, f, sizeof(hello));
            return &hello;
        }
        if (f->kind != PC_KIND_PROV_REQ) {
            return NULL; /* protocol error: drop back to waiting for HELLO */
        }
        uint8_t rsp[2 + PROV_RSP_DATA_MAX];
        size_t n = prov_handle(f->payload, f->len, rsp);
        if (usb_link_send(PC_KIND_PROV_RSP, rsp, n, pdMS_TO_TICKS(ACK_TIMEOUT_MS)) != ESP_OK) {
            return NULL;
        }
    }
}

/* Handle one HELLO. Returns the next HELLO if the mode ended with one. */
static const pc_frame_t *dispatch(const pc_frame_t *hello)
{
    if (hello->len != 2) {
        return NULL;
    }
    uint8_t version = hello->payload[0], mode = hello->payload[1], av;
    uint8_t check = pc_hello_check(version, mode, &av);
    if (check != PC_ACK_OK) {
        send_ack(av, mode, check);
        return NULL;
    }
    switch (mode) {
    case PC_MODE_UPDATE: {
        if (!store_committed()) {
            send_ack(av, mode, PC_ACK_NOT_PROVISIONED);
            return NULL;
        }
        if (send_ack(av, mode, PC_ACK_OK) != ESP_OK) {
            return NULL;
        }
        led(true);
        bool again = session_run_update();
        led(false);
        return again ? session_pending_hello() : NULL;
    }
    case PC_MODE_SESSION:
        if (!store_committed()) {
            send_ack(av, mode, PC_ACK_NOT_PROVISIONED);
            return NULL;
        }
        if (send_ack(av, mode, PC_ACK_OK) != ESP_OK) {
            return NULL;
        }
        led(true);
        bool again = session_run();
        led(false);
        return again ? session_pending_hello() : NULL;
    case PC_MODE_PROVISION:
        if (store_committed()) {
            send_ack(av, mode, PC_ACK_LOCKED);
            return NULL;
        }
        if (send_ack(av, mode, PC_ACK_OK) != ESP_OK) {
            return NULL;
        }
        return provisioning();
    default:
        send_ack(av, mode, PC_ACK_UNSUPPORTED_MODE);
        return NULL;
    }
}

static void link_task(void *arg)
{
    (void)arg;
    static pc_frame_t pending;
    bool have_pending = false;
    /* Initialised here, not in app_main: this task has a higher priority than main and runs
     * as soon as it is created. */
    ESP_ERROR_CHECK(usb_link_init(xTaskGetCurrentTaskHandle()));
    ESP_LOGI(TAG, "ready, committed=%d backend=%u", store_committed(), ks_backend());
    for (;;) {
        const pc_frame_t *f = NULL;
        if (have_pending) {
            f = &pending;
            have_pending = false;
        } else {
            usb_link_reset();
            usb_link_result_t r;
            do {
                r = usb_link_recv(USB_LINK_FOREVER, &f);
                if (r == USB_LINK_HANGUP) {
                    usb_link_reset();
                }
            } while (r != USB_LINK_FRAME || f->kind != PC_KIND_HELLO);
        }
        const pc_frame_t *next = dispatch(f);
        if (next) {
            /* Copy: the source buffer is reused by the next receive. */
            memcpy(&pending, next, sizeof(pending));
            have_pending = true;
        }
    }
}

#if CONFIG_PANICOR_BROWNOUT_SLEEP
/* Brownout interrupt (IRAM, interrupt context): sleep through the dip instead of restarting,
 * see PANICOR_BROWNOUT_SLEEP. esp_deep_sleep_start() does not return; the timer wake-up was
 * set at boot. */
static void IRAM_ATTR on_brownout(void)
{
    ESP_DRAM_LOGE(TAG, "brownout: deep sleep for %d ms", CONFIG_PANICOR_BROWNOUT_SLEEP_MS);
    esp_deep_sleep_start();
}
#endif

void app_main(void)
{
#if CONFIG_SECURE_ENABLE_TEE
    /* First: panicor's TEE brownout handler, before anything writes flash (PLAN.md C46). */
    ESP_ERROR_CHECK(panicor_tee_init());
#endif
    hostlog_init(); /* first: every later log line also goes to the host (PLAN.md C31) */
#if CONFIG_PANICOR_BROWNOUT_SLEEP
    if (esp_reset_reason() == ESP_RST_DEEPSLEEP) {
        ESP_LOGW(TAG, "woke from the brownout deep sleep");
    }
    esp_sleep_enable_timer_wakeup((uint64_t)CONFIG_PANICOR_BROWNOUT_SLEEP_MS * 1000u);
    ESP_ERROR_CHECK(esp_brownout_register_callback(on_brownout));
#endif
    ESP_LOGI(TAG, "starting");
#ifdef BOARD_LED
    gpio_config_t io = {.pin_bit_mask = 1ULL << BOARD_LED, .mode = GPIO_MODE_OUTPUT};
    gpio_config(&io);
#endif
    led(false);

    ESP_ERROR_CHECK(rng_init());
    ESP_ERROR_CHECK(store_init());
#if CONFIG_PANICOR_HARDEN_EFUSES
    secfuse_apply(); /* before the first session: hardening eFuses (PLAN.md C41 c) */
#endif
#if CONFIG_BOOTLOADER_RECOVERY_ENABLE
    secfuse_heal_bootloader(); /* running from the recovery bootloader: repair the primary (C44) */
#endif
    if (store_committed()) {
        /* Power-ups since COMMIT: the host refuses a device that was powered elsewhere. */
        /* Never inside the log macro: below the log level ESP_LOGI is compiled out, arguments
         * included (release builds log warnings only), and the boot would not be counted. */
        uint32_t boot = 0;
        for (int i = 0; i < 3 && boot == 0; i++) {
            boot = store_counter_inc(STORE_CNT_BOOT);
        }
        if (boot == 0) {
            /* An uncounted power-up is what the host's boot check must never miss: no session
             * without it. A device whose NVS takes no write could not count a session either;
             * the reset reason reaches the host's log at the next boot. */
            ESP_LOGE(TAG, "boot counter not stored: restarting");
            esp_restart();
        }
        ESP_LOGI(TAG, "boot %lu of this epoch", (unsigned long)boot);
    }
    esp_err_t ks = ks_init();
#if CONFIG_PANICOR_TEE_SELFTEST
    extern void tee_selftest(void);
    tee_selftest();
#endif
    if (ks != ESP_OK) {
        /* Without the identity key no session can be established; provisioning INFO still
         * works so the problem is visible from the host. */
        ESP_LOGE(TAG, "keystore unavailable: %s", esp_err_to_name(ks));
    }
    ESP_ERROR_CHECK(sensor_init(session_notify_latch));
    /* Put the sensor to sleep until a session: the first exchange with it. */
    esp_err_t sens = sensor_stop();
    if (sens != ESP_OK) {
        ESP_LOGE(TAG, "sensor does not answer: %s", esp_err_to_name(sens));
    }
    /* A freshly updated image must prove itself (PLAN.md C29): a failed self-check rolls back.
     * It checks what a session needs: the identity key (and, once committed, its public key)
     * and an answering sensor. */
    uint8_t pub[KS_PUBKEY_LEN];
    bool key_ok = ks == ESP_OK && (!store_committed() || (ks_has_key() && ks_public_key(pub) == ESP_OK));
    update_boot_check(key_ok && sens == ESP_OK);
    ESP_ERROR_CHECK(challenge_init());
    /* Before the link starts: a tampered device must never answer a session with OK. */
    tamper_init();

    BaseType_t ok = xTaskCreate(link_task, "link", 8192, NULL, 5, NULL);
    if (ok != pdPASS) {
        esp_restart();
    }
}
