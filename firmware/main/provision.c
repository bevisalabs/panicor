#include "provision.h"

#include <string.h>

#include "epoch.h"
#include "esp_log.h"
#include "keystore.h"
#include "mbedtls/x509_crt.h"
#include "secinfo.h"
#include "store.h"
#include "version.h"

static const char *TAG = "prov";

/* SubjectPublicKeyInfo prefix for an uncompressed P-256 point. */
static const uint8_t SPKI_P256_PREFIX[] = {0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48,
                                           0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48,
                                           0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00};

static uint8_t state(void)
{
    if (store_committed()) {
        return PROV_STATE_COMMITTED;
    }
    return ks_has_key() ? PROV_STATE_KEY : PROV_STATE_EMPTY;
}

/* COMMIT (PLAN.md C14). With a project CA, the identity certificate set by the host must be a
 * certificate over our key, issued by that CA; without one, the device issues it itself.
 * Then a new epoch: epoch key, its certificate, counters reset. */
static uint8_t check_commit(void)
{
    static uint8_t cert_der[STORE_CERT_MAX], ca_der[STORE_CERT_MAX];
    size_t cert_len, ca_len;
    uint8_t pin[STORE_PIN_LEN];
    uint8_t pub[KS_PUBKEY_LEN];
    if (!ks_has_key() || store_get_host_pin(pin) != ESP_OK) {
        return PROV_WRONG_STATE;
    }
    bool have_cert = store_get_blob(STORE_CERT, cert_der, sizeof(cert_der), &cert_len) == ESP_OK;
    bool have_ca = store_get_blob(STORE_CA, ca_der, sizeof(ca_der), &ca_len) == ESP_OK;
    if (have_cert != have_ca) {
        return PROV_WRONG_STATE; /* a certificate without its CA or a CA without a certificate */
    }
    if (ks_public_key(pub) != ESP_OK) {
        return PROV_INTERNAL;
    }
    if (have_ca) {
        uint8_t status = PROV_BAD_REQUEST;
        mbedtls_x509_crt cert, ca;
        mbedtls_x509_crt_init(&cert);
        mbedtls_x509_crt_init(&ca);
        if (epoch_parse_cert(&cert, cert_der, cert_len) != 0 || mbedtls_x509_crt_parse_der(&ca, ca_der, ca_len) != 0) {
            ESP_LOGW(TAG, "certificate does not parse");
            goto checked;
        }
        uint8_t spki[sizeof(SPKI_P256_PREFIX) + KS_PUBKEY_LEN];
        int n = mbedtls_pk_write_pubkey_der(&cert.pk, spki, sizeof(spki));
        if (n != (int)sizeof(spki) || memcmp(spki, SPKI_P256_PREFIX, sizeof(SPKI_P256_PREFIX)) != 0 ||
            memcmp(spki + sizeof(SPKI_P256_PREFIX), pub, KS_PUBKEY_LEN) != 0) {
            ESP_LOGW(TAG, "certificate key is not the device key");
            goto checked;
        }
        uint32_t flags = 0;
        if (mbedtls_x509_crt_verify(&cert, &ca, NULL, NULL, &flags, NULL, NULL) != 0) {
            ESP_LOGW(TAG, "certificate not issued by the CA (flags 0x%lx)", (unsigned long)flags);
            goto checked;
        }
        status = PROV_OK;
    checked:
        mbedtls_x509_crt_free(&cert);
        mbedtls_x509_crt_free(&ca);
        if (status != PROV_OK) {
            return status;
        }
    } else if (epoch_self_issue_identity() != ESP_OK) {
        return PROV_INTERNAL;
    }
    if (epoch_create() == ESP_OK && store_set_committed() == ESP_OK) {
        return PROV_OK;
    }
    /* A self-issued certificate is stored without its CA: left behind, every retry would see
     * "certificate without CA" (WRONG_STATE) and the device could never be committed again. */
    if (!have_ca && store_erase_blob(STORE_CERT) != ESP_OK) {
        ESP_LOGE(TAG, "COMMIT failed and its self-issued certificate could not be removed");
    }
    return PROV_INTERNAL;
}

static uint8_t dispatch(uint8_t cmd, const uint8_t *d, size_t n, uint8_t *out, size_t *out_len)
{
    *out_len = 0;
    if (cmd == PROV_CMD_INFO) {
        if (n != 0) {
            return PROV_BAD_REQUEST;
        }
        out[0] = FW_VERSION_MAJOR;
        out[1] = FW_VERSION_MINOR;
        out[2] = FW_VERSION_PATCH;
        out[3] = state();
        out[4] = ks_backend();
        ks_serial(out + 5);
        secinfo_report(out + 5 + KS_SERIAL_LEN);
        *out_len = 5 + KS_SERIAL_LEN + SECINFO_REPORT_LEN;
        return PROV_OK;
    }
    if (store_committed()) {
        return PROV_LOCKED;
    }
    switch (cmd) {
    case PROV_CMD_GENKEY:
        if (n != 1 || (d[0] & ~PROV_GENKEY_BURN_CONFIRMED) != 0) {
            return PROV_BAD_REQUEST;
        }
        if (!ks_has_key() && ks_generate_irreversible() && !(d[0] & PROV_GENKEY_BURN_CONFIRMED)) {
            return PROV_CONFIRM_REQUIRED;
        }
        if (ks_backend() == KS_BACKEND_SOFTWARE && store_erase_blob(STORE_CERT) != ESP_OK) {
            return PROV_INTERNAL; /* a certificate for the old key must not survive */
        }
        esp_err_t gen = ks_generate(out);
        if (gen == ESP_ERR_NOT_FOUND && ks_has_key()) {
            return PROV_PUBKEY_UNKNOWN;
        }
        if (gen != ESP_OK) {
            return PROV_INTERNAL;
        }
        *out_len = KS_PUBKEY_LEN;
        return PROV_OK;
    case PROV_CMD_SET_PUBKEY: {
        if (n != KS_PUBKEY_LEN || d[0] != 0x04) {
            return PROV_BAD_REQUEST;
        }
        esp_err_t e = ks_adopt_public_key(d);
        return e == ESP_OK ? PROV_OK : e == ESP_ERR_INVALID_ARG ? PROV_BAD_REQUEST : PROV_WRONG_STATE;
    }
    case PROV_CMD_SET_CERT:
    case PROV_CMD_SET_CA:
        if (n == 0 || n > STORE_CERT_MAX) {
            return PROV_BAD_REQUEST;
        }
        return store_set_blob(cmd == PROV_CMD_SET_CERT ? STORE_CERT : STORE_CA, d, n) == ESP_OK ? PROV_OK
                                                                                               : PROV_INTERNAL;
    case PROV_CMD_SET_HOST_PIN:
        if (n != STORE_PIN_LEN) {
            return PROV_BAD_REQUEST;
        }
        return store_set_host_pin(d) == ESP_OK ? PROV_OK : PROV_INTERNAL;
    case PROV_CMD_COMMIT:
        if (n != 0) {
            return PROV_BAD_REQUEST;
        }
        return check_commit();
    default:
        return PROV_BAD_REQUEST;
    }
}

size_t prov_handle(const uint8_t *req, size_t len, uint8_t rsp[2 + PROV_RSP_DATA_MAX])
{
    if (len == 0) {
        rsp[0] = 0;
        rsp[1] = PROV_BAD_REQUEST;
        return 2;
    }
    size_t data_len = 0;
    rsp[0] = req[0];
    rsp[1] = dispatch(req[0], req + 1, len - 1, rsp + 2, &data_len);
    ESP_LOGI(TAG, "cmd %u -> status %u", req[0], rsp[1]);
    return 2 + data_len;
}
