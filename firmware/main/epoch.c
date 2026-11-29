#include "epoch.h"

#include <stdio.h>
#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "keystore.h"
#include "mbedtls/ecp.h"
#include "mbedtls/oid.h"
#include "mbedtls/sha256.h"
#include "rng.h"
#include "store.h"

static const char *TAG = "epoch";

#define DEVICE_DOMAIN ".dev.panicor.invalid"
/* The device has no clock: a fixed window covering its life (as panicor-pki). */
#define VALID_FROM "20260101000000"
#define VALID_TO "99991231000000"
#define CERT_BUF 1024

esp_err_t epoch_identity(uint8_t id[32])
{
    uint8_t pub[KS_PUBKEY_LEN];
    ESP_RETURN_ON_ERROR(ks_public_key(pub), TAG, "public key");
    return mbedtls_sha256(pub, sizeof(pub), id, 0) == 0 ? ESP_OK : ESP_FAIL;
}

static void id16(const uint8_t id[32], char out[17])
{
    for (int i = 0; i < 8; i++) {
        snprintf(out + 2 * i, 3, "%02x", id[i]);
    }
}

/* The IK public key as a (public-only) pk context: the eFuse key cannot export it. */
static int ik_public(mbedtls_pk_context *pk)
{
    uint8_t pub[KS_PUBKEY_LEN];
    if (ks_public_key(pub) != ESP_OK) {
        return -1;
    }
    int r = mbedtls_pk_setup(pk, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY));
    if (r != 0) {
        return r;
    }
    mbedtls_ecp_keypair *kp = mbedtls_pk_ec(*pk);
    r = mbedtls_ecp_group_load(&kp->MBEDTLS_PRIVATE(grp), MBEDTLS_ECP_DP_SECP256R1);
    if (r != 0) {
        return r;
    }
    return mbedtls_ecp_point_read_binary(&kp->MBEDTLS_PRIVATE(grp), &kp->MBEDTLS_PRIVATE(Q), pub, sizeof(pub));
}

static int random_serial(mbedtls_x509write_cert *crt)
{
    uint8_t serial[16];
    int r = rng_mbedtls(NULL, serial, sizeof(serial));
    if (r != 0) {
        return r;
    }
    serial[0] = (serial[0] & 0x7f) | 0x01; /* positive, no leading zero */
    return mbedtls_x509write_crt_set_serial_raw(crt, serial, sizeof(serial));
}

/* nameConstraints { permittedSubtrees [0] { GeneralSubtree { dNSName [2] name } } } */
static size_t name_constraints(const char *name, uint8_t *out, size_t cap)
{
    size_t n = strlen(name);
    size_t total = 2 + 2 + 2 + 2 + n;
    if (n > 100 || total > cap) {
        return 0;
    }
    uint8_t *p = out;
    *p++ = 0x30; /* NameConstraints SEQUENCE */
    *p++ = (uint8_t)(6 + n);
    *p++ = 0xA0; /* permittedSubtrees [0] */
    *p++ = (uint8_t)(4 + n);
    *p++ = 0x30; /* GeneralSubtree SEQUENCE */
    *p++ = (uint8_t)(2 + n);
    *p++ = 0x82; /* dNSName [2] IA5String */
    *p++ = (uint8_t)n;
    memcpy(p, name, n);
    return total;
}

/* Write a certificate signed by IK; stores the DER into `blob`. */
static esp_err_t issue(mbedtls_x509write_cert *crt, store_blob_t blob)
{
    mbedtls_pk_context ik;
    mbedtls_pk_init(&ik);
    static uint8_t buf[CERT_BUF];
    esp_err_t err = ESP_FAIL;
    if (ks_tls_key(&ik) != ESP_OK) {
        goto out;
    }
    mbedtls_x509write_crt_set_issuer_key(crt, &ik);
    /* The signature uses the IK (eFuse: the ECDSA peripheral, via the wrapped mbedTLS
     * signer; VERIFY on hardware, docs/hardware-tests.md 4.1). */
    int n = mbedtls_x509write_crt_der(crt, buf, sizeof(buf), rng_mbedtls, NULL);
    if (n <= 0 || n > STORE_CERT_MAX) {
        ESP_LOGE(TAG, "writing the certificate failed: %d", n);
        goto out;
    }
    err = store_set_blob(blob, buf + sizeof(buf) - n, (size_t)n);
out:
    mbedtls_pk_free(&ik);
    return err;
}

/* AKID of a certificate issued by IK: the SKID of the stored IK certificate, copied (it then
 * matches however the IK certificate was issued: by the project CA or self-issued). 0: set,
 * 1: the IK certificate has no SKID (nothing set), < 0: error. */
static int set_akid_from_ik(mbedtls_x509write_cert *crt)
{
    static uint8_t der[STORE_CERT_MAX];
    size_t len = 0;
    if (store_get_blob(STORE_CERT, der, sizeof(der), &len) != ESP_OK) {
        return -1;
    }
    mbedtls_x509_crt ik;
    mbedtls_x509_crt_init(&ik);
    int r = epoch_parse_cert(&ik, der, len);
    if (r == 0) {
        const mbedtls_x509_buf *id = &ik.subject_key_id;
        if (id->len == 0 || id->len > 64) {
            r = 1;
        } else {
            /* AuthorityKeyIdentifier ::= SEQUENCE { keyIdentifier [0] IMPLICIT OCTET STRING } */
            uint8_t v[4 + 64];
            v[0] = 0x30;
            v[1] = (uint8_t)(id->len + 2);
            v[2] = 0x80;
            v[3] = (uint8_t)id->len;
            memcpy(v + 4, id->p, id->len);
            r = mbedtls_x509write_crt_set_extension(crt, MBEDTLS_OID_AUTHORITY_KEY_IDENTIFIER,
                                                    MBEDTLS_OID_SIZE(MBEDTLS_OID_AUTHORITY_KEY_IDENTIFIER), 0, v,
                                                    id->len + 4);
        }
    }
    mbedtls_x509_crt_free(&ik);
    return r;
}

static esp_err_t common(mbedtls_x509write_cert *crt, const char *subject, const char *issuer)
{
    mbedtls_x509write_crt_set_version(crt, MBEDTLS_X509_CRT_VERSION_3);
    mbedtls_x509write_crt_set_md_alg(crt, MBEDTLS_MD_SHA256);
    if (mbedtls_x509write_crt_set_subject_name(crt, subject) != 0 ||
        mbedtls_x509write_crt_set_issuer_name(crt, issuer) != 0 || random_serial(crt) != 0 ||
        mbedtls_x509write_crt_set_validity(crt, VALID_FROM, VALID_TO) != 0) {
        return ESP_FAIL;
    }
    return ESP_OK;
}

static void names(char ik_dn[64], char ek_dn[64], char dns[48])
{
    uint8_t id[32] = {0};
    char label[17];
    epoch_identity(id);
    id16(id, label);
    snprintf(ik_dn, 64, "O=panicor,CN=panicor device %s", label);
    snprintf(ek_dn, 64, "O=panicor,CN=panicor epoch %s", label);
    snprintf(dns, 48, "%s" DEVICE_DOMAIN, label);
}

esp_err_t epoch_self_issue_identity(void)
{
    char ik_dn[64], ek_dn[64], dns[48];
    names(ik_dn, ek_dn, dns);
    mbedtls_x509write_cert crt;
    mbedtls_x509write_crt_init(&crt);
    mbedtls_pk_context pub;
    mbedtls_pk_init(&pub);
    uint8_t nc[128];
    size_t nc_len = name_constraints(dns, nc, sizeof(nc));
    esp_err_t err = ESP_FAIL;
    if (ik_public(&pub) != 0 || nc_len == 0 || common(&crt, ik_dn, ik_dn) != ESP_OK) {
        goto out;
    }
    mbedtls_x509write_crt_set_subject_key(&crt, &pub);
    /* A CA certificate: SKID (RFC 5280 4.2.1.2), the EK's AKID points to it. */
    if (mbedtls_x509write_crt_set_subject_key_identifier(&crt) != 0 ||
        mbedtls_x509write_crt_set_basic_constraints(&crt, 1, 0) != 0 ||
        mbedtls_x509write_crt_set_key_usage(&crt, MBEDTLS_X509_KU_KEY_CERT_SIGN | MBEDTLS_X509_KU_DIGITAL_SIGNATURE) != 0 ||
        mbedtls_x509write_crt_set_extension(&crt, MBEDTLS_OID_NAME_CONSTRAINTS,
                                            MBEDTLS_OID_SIZE(MBEDTLS_OID_NAME_CONSTRAINTS), 1, nc, nc_len) != 0) {
        goto out;
    }
    err = issue(&crt, STORE_CERT);
    if (err == ESP_OK) {
        ESP_LOGI(TAG, "self-issued identity certificate %s", ik_dn);
    }
out:
    mbedtls_x509write_crt_free(&crt);
    mbedtls_pk_free(&pub);
    return err;
}

esp_err_t epoch_create(void)
{
    char ik_dn[64], ek_dn[64], dns[48];
    names(ik_dn, ek_dn, dns);
    mbedtls_x509write_cert crt;
    mbedtls_x509write_crt_init(&crt);
    mbedtls_pk_context ek;
    mbedtls_pk_init(&ek);
    static uint8_t key_der[160];
    esp_err_t err = ESP_FAIL;

    if (mbedtls_pk_setup(&ek, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY)) != 0 ||
        mbedtls_ecp_gen_key(MBEDTLS_ECP_DP_SECP256R1, mbedtls_pk_ec(ek), rng_mbedtls, NULL) != 0) {
        ESP_LOGE(TAG, "epoch key generation failed");
        goto out;
    }
    if (common(&crt, ek_dn, ik_dn) != ESP_OK) {
        goto out;
    }
    mbedtls_x509write_crt_set_subject_key(&crt, &ek);
    int akid = set_akid_from_ik(&crt);
    if (akid < 0 || mbedtls_x509write_crt_set_subject_key_identifier(&crt) != 0) {
        ESP_LOGE(TAG, "key identifiers: %d", akid);
        goto out;
    }
    if (akid == 1) {
        ESP_LOGW(TAG, "identity certificate without SKID: EK certificate without AKID");
    }
    mbedtls_asn1_sequence eku = {
        .buf = {.tag = MBEDTLS_ASN1_OID, .len = MBEDTLS_OID_SIZE(MBEDTLS_OID_SERVER_AUTH),
                .p = (unsigned char *)MBEDTLS_OID_SERVER_AUTH},
        .next = NULL,
    };
    mbedtls_x509_san_list san = {
        .node = {.type = MBEDTLS_X509_SAN_DNS_NAME,
                 .san = {.unstructured_name = {.tag = MBEDTLS_ASN1_IA5_STRING, .len = strlen(dns),
                                               .p = (unsigned char *)dns}}},
        .next = NULL,
    };
    if (mbedtls_x509write_crt_set_basic_constraints(&crt, 0, -1) != 0 ||
        mbedtls_x509write_crt_set_key_usage(&crt, MBEDTLS_X509_KU_DIGITAL_SIGNATURE) != 0 ||
        mbedtls_x509write_crt_set_ext_key_usage(&crt, &eku) != 0 ||
        mbedtls_x509write_crt_set_subject_alternative_name(&crt, &san) != 0) {
        goto out;
    }
    int n = mbedtls_pk_write_key_der(&ek, key_der, sizeof(key_der));
    if (n <= 0) {
        goto out;
    }
    /* Key before certificate: a certificate without its key is never left behind. */
    if (store_set_blob(STORE_EK_KEY, key_der + sizeof(key_der) - n, (size_t)n) != ESP_OK ||
        issue(&crt, STORE_EK_CERT) != ESP_OK || store_reset_counters() != ESP_OK) {
        goto out;
    }
    ESP_LOGI(TAG, "new epoch: %s", ek_dn);
    err = ESP_OK;
out:
    mbedtls_platform_zeroize(key_der, sizeof(key_der));
    mbedtls_x509write_crt_free(&crt);
    mbedtls_pk_free(&ek);
    return err;
}

static int accept_name_constraints(void *ctx, mbedtls_x509_crt const *crt, mbedtls_x509_buf const *oid,
                                   int critical, const unsigned char *p, const unsigned char *end)
{
    (void)ctx;
    (void)crt;
    (void)critical;
    (void)p;
    (void)end;
    /* Checked by the host (webpki); the device only presents the certificate. */
    return MBEDTLS_OID_CMP(MBEDTLS_OID_NAME_CONSTRAINTS, oid) == 0 ? 0 : -1;
}

int epoch_parse_cert(mbedtls_x509_crt *chain, const uint8_t *der, size_t len)
{
    return mbedtls_x509_crt_parse_der_with_ext_cb(chain, der, len, 1, accept_name_constraints, NULL);
}

esp_err_t epoch_tls_identity(mbedtls_x509_crt *chain, mbedtls_pk_context *key)
{
    static uint8_t der[STORE_CERT_MAX];
    size_t len;
    if (store_get_blob(STORE_EK_CERT, der, sizeof(der), &len) != ESP_OK || epoch_parse_cert(chain, der, len) != 0 ||
        store_get_blob(STORE_CERT, der, sizeof(der), &len) != ESP_OK || epoch_parse_cert(chain, der, len) != 0) {
        return ESP_FAIL;
    }
    if (store_get_blob(STORE_EK_KEY, der, sizeof(der), &len) != ESP_OK) {
        return ESP_FAIL;
    }
    int r = mbedtls_pk_parse_key(key, der, len, NULL, 0, rng_mbedtls, NULL);
    mbedtls_platform_zeroize(der, sizeof(der));
    return r == 0 ? ESP_OK : ESP_FAIL;
}
