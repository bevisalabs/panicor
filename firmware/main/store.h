/* Provisioning data in NVS (namespace "panicor"). In release builds NVS is encrypted
 * (docs/hardening.md). Nothing here is secret except the software-backend key. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

#define STORE_CERT_MAX 1000
#define STORE_PIN_LEN 32

/* STORE_CERT: identity (IK) certificate, from the project CA or self-issued at COMMIT.
 * STORE_CA: project CA (optional). STORE_EK_CERT / STORE_EK_KEY: epoch key certificate and
 * private key (SEC1 DER), created at COMMIT (epoch.c). */
typedef enum { STORE_CERT = 0, STORE_CA = 1, STORE_EK_CERT = 2, STORE_EK_KEY = 3 } store_blob_t;

/* Counters since COMMIT (reported in STATUS, docs/protocol.md). */
typedef enum { STORE_CNT_BOOT = 0, STORE_CNT_TAMPER = 1 } store_counter_t;
uint32_t store_counter(store_counter_t which);
/* Add one and commit; returns the new value (0 if writing failed). */
uint32_t store_counter_inc(store_counter_t which);
/* Boot and tamper counters to 0, session state cleared (COMMIT). */
esp_err_t store_reset_counters(void);

/* Session state since COMMIT (PLAN.md C17): count, chain and the boot counts of the last
 * sessions (newest last, 0 = none). One NVS entry, so a power loss cannot separate them. */
#define STORE_RECENT_BOOTS 8
typedef struct {
    uint32_t count;
    uint8_t chain[32];
    uint32_t boots[STORE_RECENT_BOOTS];
} store_session_t;
/* All zero before the first session. */
esp_err_t store_get_session(store_session_t *s);
esp_err_t store_set_session(const store_session_t *s);

esp_err_t store_init(void);

bool store_committed(void);
esp_err_t store_set_committed(void);

/* Certificates (DER). load returns ESP_ERR_NOT_FOUND when absent. */
esp_err_t store_set_blob(store_blob_t which, const uint8_t *der, size_t len);
esp_err_t store_get_blob(store_blob_t which, uint8_t *der, size_t cap, size_t *len);
esp_err_t store_erase_blob(store_blob_t which);

esp_err_t store_set_host_pin(const uint8_t pin[STORE_PIN_LEN]);
esp_err_t store_get_host_pin(uint8_t pin[STORE_PIN_LEN]);

/* Raw P-256 private scalar for the software keystore backend. */
esp_err_t store_set_sw_key(const uint8_t d[32]);
esp_err_t store_get_sw_key(uint8_t d[32]);

/* Public key of the eFuse ECDSA backend (uncompressed SEC1), which the hardware cannot
 * export. A cache only: it can be recovered from the eFuse key (keystore_ecdsa.c). */
#define STORE_PUBKEY_LEN 65
esp_err_t store_set_pubkey(const uint8_t pub[STORE_PUBKEY_LEN]);
esp_err_t store_get_pubkey(uint8_t pub[STORE_PUBKEY_LEN]);
esp_err_t store_erase_pubkey(void);

/* Tamper flag (tamper.c). Set once, never cleared by the firmware: only erasing NVS, which
 * also removes the provisioning, resets it. */
esp_err_t store_set_tampered(void);
bool store_tampered(void);
