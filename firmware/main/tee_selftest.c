/* Self-test of the TEE certify policy on the chip (PLAN.md C46, CONFIG_PANICOR_TEE_SELFTEST,
 * development only): the device key must certify only its own or the TEE epoch key, refuse
 * everything else, and reject pointers that are not app memory. Results go to the log
 * (and with it to the host log). */
#include "sdkconfig.h"

#if CONFIG_PANICOR_TEE_SELFTEST

#include <string.h>

#include "esp_attr.h"
#include "esp_log.h"
#include "esp_system.h"
#include "keystore.h"
#include "mbedtls/asn1.h"
#include "panicor_tee.h"
#include "pcrypto.h"
#include "store.h"
#include "tbs_vectors.h" /* components/panicor_core/test: TBSCertificates of foreign keys */

static const char *TAG = "tee-selftest";
static int s_fail;

static void expect(const char *what, esp_err_t got, esp_err_t want)
{
    bool ok = got == want;
    s_fail += !ok;
    ESP_LOGW(TAG, "%s %s: %s (want %s)", ok ? "PASS" : "FAIL", what, esp_err_to_name(got), esp_err_to_name(want));
}

/* The TBSCertificate inside a stored certificate. */
static bool tbs_of(store_blob_t which, uint8_t *der, size_t cap, const uint8_t **tbs, size_t *tbs_len)
{
    size_t len = 0, l;
    if (store_get_blob(which, der, cap, &len) != ESP_OK) {
        return false;
    }
    unsigned char *p = der, *end = der + len;
    if (mbedtls_asn1_get_tag(&p, end, &l, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE) != 0) {
        return false;
    }
    const uint8_t *start = p;
    if (mbedtls_asn1_get_tag(&p, end, &l, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE) != 0) {
        return false;
    }
    *tbs = start;
    *tbs_len = (size_t)(p + l - start);
    return true;
}

/* The epoch certificate's TBS with "panicor epoch " renamed to "panicor attestation"-like
 * text of the same length: the TEE must refuse to certify the epoch key under another name. */
static void renamed_epoch(void)
{
    static uint8_t der[STORE_CERT_MAX];
    const uint8_t *tbs;
    size_t n;
    if (!tbs_of(STORE_EK_CERT, der, sizeof(der), &tbs, &n)) {
        ESP_LOGW(TAG, "SKIP epoch key under another name: no certificate stored");
        return;
    }
    static uint8_t copy[STORE_CERT_MAX];
    memcpy(copy, tbs, n);
    bool renamed = false;
    for (size_t i = 0; i + 14 <= n; i++) {
        if (memcmp(copy + i, "panicor epoch ", 14) == 0) {
            memcpy(copy + i, "panicor attest", 14); /* same length: the DER stays valid */
            renamed = true;
        }
    }
    uint8_t sig[PANICOR_TEE_SIG_LEN];
    expect("epoch key under another name", renamed ? panicor_tee_ik_certify(copy, n, sig) : ESP_FAIL,
           ESP_ERR_NOT_ALLOWED);
}

static void positive(const char *what, store_blob_t which)
{
    static uint8_t der[STORE_CERT_MAX];
    const uint8_t *tbs;
    size_t n;
    if (!tbs_of(which, der, sizeof(der), &tbs, &n)) {
        ESP_LOGW(TAG, "SKIP %s: no certificate stored", what);
        return;
    }
    uint8_t sig[PANICOR_TEE_SIG_LEN], hash[32], pub[PANICOR_TEE_PUB_LEN];
    esp_err_t e = panicor_tee_ik_certify(tbs, n, sig);
    if (e == ESP_OK && (pc_sha256(tbs, n, hash) != ESP_OK || panicor_tee_ik_pubkey(pub) != ESP_OK ||
                        pc_p256_verify(pub, hash, sig) != ESP_OK)) {
        e = ESP_ERR_INVALID_CRC; /* signed, but the signature does not verify */
    }
    expect(what, e, ESP_OK);
}

/* Once per power-up: run the TEE brownout handler; after the reset the app must see the
 * brownout reason (set by the TEE handler). RTC memory survives the software reset. */
static RTC_NOINIT_ATTR uint32_t s_bod_state;
#define BOD_ARMED 0xB0D0A11Du

static void brownout(void)
{
    if (s_bod_state == BOD_ARMED) {
        s_bod_state = 0;
        expect("TEE brownout handler: reset reason after it", esp_reset_reason() == ESP_RST_BROWNOUT ? ESP_OK : ESP_FAIL,
               ESP_OK);
        ESP_LOGW(TAG, "reset reason %d", (int)esp_reset_reason());
        return;
    }
    if (esp_reset_reason() == ESP_RST_POWERON || esp_reset_reason() == ESP_RST_USB) {
        ESP_LOGW(TAG, "TEE brownout handler: running it (the chip resets)");
        s_bod_state = BOD_ARMED;
        esp_err_t e = panicor_tee_bod_test();
        s_bod_state = 0;
        expect("TEE brownout handler: reset", e, ESP_OK); /* only reached when it did not reset */
    }
}

void tee_selftest(void)
{
    uint8_t sig[PANICOR_TEE_SIG_LEN], pub[PANICOR_TEE_PUB_LEN];
    static const uint8_t junk[32] = {0x30, 0x1e, 0x02, 0x01, 0x01};
    s_fail = 0;
    ESP_LOGW(TAG, "start");
    expect("public key", panicor_tee_ik_pubkey(pub), ESP_OK);
    expect("certificate for a foreign P-256 key", panicor_tee_ik_certify(TBS_EK, sizeof(TBS_EK), sig),
           ESP_ERR_NOT_ALLOWED);
    expect("ecdsa-with-SHA384 certificate", panicor_tee_ik_certify(TBS_SHA384, sizeof(TBS_SHA384), sig),
           ESP_ERR_INVALID_ARG);
    expect("P-384 subject key", panicor_tee_ik_certify(TBS_P384_SUBJECT, sizeof(TBS_P384_SUBJECT), sig),
           ESP_ERR_INVALID_ARG);
    expect("not a certificate", panicor_tee_ik_certify(junk, sizeof(junk), sig), ESP_ERR_INVALID_ARG);
    expect("length 0", panicor_tee_ik_certify(TBS_EK, 0, sig), ESP_ERR_INVALID_ARG);
    expect("length above the limit", panicor_tee_ik_certify(TBS_EK, PANICOR_TEE_TBS_MAX + 1, sig),
           ESP_ERR_INVALID_ARG);
    /* TEE memory (start of the TEE's IRAM) as input or output: refused before any use */
    expect("input in TEE memory", panicor_tee_ik_certify((const uint8_t *)0x40800000, 64, sig), ESP_ERR_INVALID_ARG);
    expect("output in TEE memory", panicor_tee_ik_certify(TBS_EK, sizeof(TBS_EK), (uint8_t *)0x40801000),
           ESP_ERR_INVALID_ARG);
    expect("public key into TEE memory", panicor_tee_ik_pubkey((uint8_t *)0x40801000), ESP_ERR_INVALID_ARG);
    positive("epoch certificate (TEE epoch key)", STORE_EK_CERT);
    renamed_epoch();
    positive("identity certificate (device key itself)", STORE_CERT);
    brownout();
    ESP_LOGW(TAG, "done: %d failure(s)", s_fail);
}

#endif
