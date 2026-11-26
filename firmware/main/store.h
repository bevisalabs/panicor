/* Provisioning data in NVS (namespace "panicor"). In release builds NVS is encrypted
 * (docs/hardening.md). Nothing here is secret except the software-backend key. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

#define STORE_CERT_MAX 1000
#define STORE_PIN_LEN 32

typedef enum { STORE_CERT = 0, STORE_CA = 1 } store_blob_t;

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

/* Tamper flag (tamper.c). Set once, never cleared by the firmware: only erasing NVS, which
 * also removes the provisioning, resets it. */
esp_err_t store_set_tampered(void);
bool store_tampered(void);
