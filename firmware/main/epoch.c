#include "epoch.h"

#include <stdio.h>
#include <string.h>

#include "esp_check.h"
#include "esp_log.h"
#include "keystore.h"
#include "mbedtls/asn1.h"
#include "mbedtls/oid.h"
#include "mbedtls/platform_util.h"
#include "pcrypto.h"
#include "rng.h"
#include "sdkconfig.h"
#include "store.h"
#if CONFIG_SECURE_ENABLE_TEE
#include "esp_tee_sec_storage.h"
#include "panicor_tee.h"
#include "psa_crypto_driver_esp_ecdsa.h"
#endif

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
    return pc_sha256(pub, sizeof(pub), id);
}

static void id16(const uint8_t id[32], char out[17])
{
    for (int i = 0; i < 8; i++) {
        snprintf(out + 2 * i, 3, "%02x", id[i]);
    }
}

/* A P-256 public key (65-byte point) as a public-only pk context. */
static int public_pk(const uint8_t pub[KS_PUBKEY_LEN], mbedtls_pk_context *pk)
{
    psa_key_attributes_t a = PSA_KEY_ATTRIBUTES_INIT;
    psa_set_key_type(&a, PSA_KEY_TYPE_ECC_PUBLIC_KEY(PSA_ECC_FAMILY_SECP_R1));
    psa_set_key_bits(&a, 256);
    psa_set_key_usage_flags(&a, PSA_KEY_USAGE_VERIFY_HASH | PSA_KEY_USAGE_EXPORT);
    psa_set_key_algorithm(&a, PSA_ALG_ECDSA(PSA_ALG_SHA_256));
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    int r = psa_import_key(&a, pub, KS_PUBKEY_LEN, &id) == PSA_SUCCESS ? mbedtls_pk_copy_public_from_psa(id, pk) : -1;
    psa_destroy_key(id);
    psa_reset_key_attributes(&a);
    return r;
}

/* The IK public key as a public-only pk context (the eFuse key cannot export it itself). */
static int ik_public(mbedtls_pk_context *pk)
{
    uint8_t pub[KS_PUBKEY_LEN];
    return ks_public_key(pub) == ESP_OK ? public_pk(pub, pk) : -1;
}

#if CONFIG_SECURE_ENABLE_TEE
/* The epoch key in the TEE's secure storage (PLAN.md C46): the app never sees its private
 * part; TLS signs through the TEE, and only this key (or IK) gets an IK certificate. */
static const esp_tee_sec_storage_key_cfg_t EK_CFG = {.id = PANICOR_TEE_EK_ID,
                                                     .type = ESP_SEC_STG_KEY_ECDSA_SECP256R1};

/* A new EK in the TEE (the previous one is deleted) as a public-only pk context. */
static esp_err_t ek_new(mbedtls_pk_context *pk)
{
    esp_tee_sec_storage_clear_key(EK_CFG.id); /* may not exist */
    esp_tee_sec_storage_ecdsa_pubkey_t p;
    ESP_RETURN_ON_ERROR(esp_tee_sec_storage_gen_key(&EK_CFG), TAG, "TEE: epoch key");
    ESP_RETURN_ON_ERROR(esp_tee_sec_storage_ecdsa_get_pubkey(&EK_CFG, &p), TAG, "TEE: epoch public key");
    uint8_t pub[KS_PUBKEY_LEN] = {0x04};
    memcpy(pub + 1, p.pub_x, 32);
    memcpy(pub + 33, p.pub_y, 32);
    return public_pk(pub, pk) == 0 ? ESP_OK : ESP_FAIL;
}

/* The PSA key of the current TLS identity (an opaque reference to the TEE key). */
static mbedtls_svc_key_id_t s_ek_tls = MBEDTLS_SVC_KEY_ID_INIT;
#endif

static int random_serial(mbedtls_x509write_cert *crt)
{
    uint8_t serial[16];
    if (rng_fill(serial, sizeof(serial)) != ESP_OK) {
        return -1;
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

/* DER length octets for `n` (n < 64 KB). */
static size_t der_len(uint8_t *p, size_t n)
{
    if (n < 0x80) {
        p[0] = (uint8_t)n;
        return 1;
    }
    if (n < 0x100) {
        p[0] = 0x81;
        p[1] = (uint8_t)n;
        return 2;
    }
    p[0] = 0x82;
    p[1] = (uint8_t)(n >> 8);
    p[2] = (uint8_t)n;
    return 3;
}

/* Write a certificate signed by IK; stores the DER into `blob`.
 *
 * mbedTLS writes the certificate with a throwaway issuer key; its TBSCertificate and
 * signatureAlgorithm (ecdsa-with-SHA256, the same for every P-256 issuer) are kept, and
 * the signature is replaced by IK's over SHA-256(TBSCertificate). Written for the ESP32-H2,
 * whose eFuse key had no public key export (mbedTLS's pk layer needs one for an issuer key);
 * the C5 has it, so mbedtls_pk_wrap_psa would now work too (TODO.md). The result is checked
 * against IK's public key before it is stored. */
static esp_err_t issue(mbedtls_x509write_cert *crt, store_blob_t blob)
{
    static uint8_t buf[CERT_BUF], out[CERT_BUF];
    mbedtls_pk_context tmp;
    mbedtls_pk_init(&tmp);
    psa_key_attributes_t a;
    pc_p256_attributes(&a, false);
    mbedtls_svc_key_id_t tmp_id = MBEDTLS_SVC_KEY_ID_INIT;
    esp_err_t err = ESP_FAIL;
    if (psa_generate_key(&a, &tmp_id) != PSA_SUCCESS || mbedtls_pk_wrap_psa(&tmp, tmp_id) != 0) {
        goto out;
    }
    mbedtls_x509write_crt_set_issuer_key(crt, &tmp);
    int n = mbedtls_x509write_crt_der(crt, buf, sizeof(buf));
    if (n <= 0) {
        ESP_LOGE(TAG, "writing the certificate failed: %d", n);
        goto out;
    }
    /* Certificate ::= SEQUENCE { tbsCertificate, signatureAlgorithm, signatureValue } */
    unsigned char *p = buf + sizeof(buf) - n, *end = buf + sizeof(buf);
    size_t len;
    if (mbedtls_asn1_get_tag(&p, end, &len, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE) != 0) {
        goto out;
    }
    const uint8_t *tbs = p;
    if (mbedtls_asn1_get_tag(&p, end, &len, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE) != 0) {
        goto out;
    }
    p += len;
    size_t tbs_len = (size_t)(p - tbs);
    const uint8_t *alg = p;
    if (mbedtls_asn1_get_tag(&p, end, &len, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE) != 0) {
        goto out;
    }
    p += len;
    size_t alg_len = (size_t)(p - alg);

    uint8_t hash[32], raw[PC_P256_SIG_LEN], der[PC_P256_DER_MAX], pub[KS_PUBKEY_LEN];
    size_t der_n;
    if (pc_sha256(tbs, tbs_len, hash) != ESP_OK || ks_certify(tbs, tbs_len, raw) != ESP_OK ||
        (der_n = pc_p256_sig_to_der(raw, der, sizeof(der))) == 0 || ks_public_key(pub) != ESP_OK ||
        pc_p256_verify(pub, hash, raw) != ESP_OK) {
        ESP_LOGE(TAG, "signing the certificate with IK failed");
        goto out;
    }
    /* signatureValue BIT STRING { 0 unused bits, ECDSA-Sig-Value } */
    uint8_t bits[4 + PC_P256_DER_MAX];
    size_t b = 0;
    bits[b++] = MBEDTLS_ASN1_BIT_STRING;
    b += der_len(bits + b, der_n + 1);
    bits[b++] = 0;
    memcpy(bits + b, der, der_n);
    b += der_n;
    size_t body = tbs_len + alg_len + b, total = 0;
    out[total++] = MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE;
    total += der_len(out + total, body);
    if (total + body > STORE_CERT_MAX || total + body > sizeof(out)) {
        ESP_LOGE(TAG, "certificate too large: %u", (unsigned)(total + body));
        goto out;
    }
    memcpy(out + total, tbs, tbs_len);
    memcpy(out + total + tbs_len, alg, alg_len);
    memcpy(out + total + tbs_len + alg_len, bits, b);
    err = store_set_blob(blob, out, total + body);
out:
    mbedtls_pk_free(&tmp);
    psa_destroy_key(tmp_id);
    psa_reset_key_attributes(&a);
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
    psa_key_attributes_t a;
    pc_p256_attributes(&a, true);
    mbedtls_svc_key_id_t ek_id = MBEDTLS_SVC_KEY_ID_INIT;

#if CONFIG_SECURE_ENABLE_TEE
    if (ek_new(&ek) != ESP_OK) {
        ESP_LOGE(TAG, "epoch key generation in the TEE failed");
        goto out;
    }
#else
    if (psa_generate_key(&a, &ek_id) != PSA_SUCCESS || mbedtls_pk_wrap_psa(&ek, ek_id) != 0) {
        ESP_LOGE(TAG, "epoch key generation failed");
        goto out;
    }
#endif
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
#if CONFIG_SECURE_ENABLE_TEE
    /* The key is in the TEE already; no software copy may remain from a build without it.
     * The attestation certificate belongs to the epoch: issued again on first use. */
    store_erase_blob(STORE_EK_KEY);
    store_erase_blob(STORE_ATT_CERT);
    if (issue(&crt, STORE_EK_CERT) != ESP_OK || store_reset_counters() != ESP_OK) {
        goto out;
    }
#else
    int n = mbedtls_pk_write_key_der(&ek, key_der, sizeof(key_der));
    if (n <= 0) {
        goto out;
    }
    /* Key before certificate: a certificate without its key is never left behind. */
    if (store_set_blob(STORE_EK_KEY, key_der + sizeof(key_der) - n, (size_t)n) != ESP_OK ||
        issue(&crt, STORE_EK_CERT) != ESP_OK || store_reset_counters() != ESP_OK) {
        goto out;
    }
#endif
    ESP_LOGI(TAG, "new epoch: %s", ek_dn);
    err = ESP_OK;
out:
    mbedtls_platform_zeroize(key_der, sizeof(key_der));
    mbedtls_x509write_crt_free(&crt);
    mbedtls_pk_free(&ek);
    psa_destroy_key(ek_id);
    psa_reset_key_attributes(&a);
    return err;
}

#if CONFIG_SECURE_ENABLE_TEE
/* "O=panicor, CN=panicor attestation <id16>", issued by IK: binds ESP-TEE's attestation key
 * (TEE-only) to the device; the TEE certifies it only for that key. */
static esp_err_t issue_attest_cert(void)
{
    char ik_dn[64], ek_dn[64], dns[48], att_dn[64];
    names(ik_dn, ek_dn, dns);
    uint8_t id[32] = {0};
    char label[17];
    epoch_identity(id);
    id16(id, label);
    snprintf(att_dn, sizeof(att_dn), "O=panicor,CN=panicor attestation %s", label);
    uint8_t pub[KS_PUBKEY_LEN];
    ESP_RETURN_ON_ERROR(panicor_tee_att_pubkey(pub), TAG, "TEE: attestation key");
    mbedtls_x509write_cert crt;
    mbedtls_x509write_crt_init(&crt);
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    esp_err_t err = ESP_FAIL;
    if (public_pk(pub, &pk) != 0 || common(&crt, att_dn, ik_dn) != ESP_OK) {
        goto out;
    }
    mbedtls_x509write_crt_set_subject_key(&crt, &pk);
    if (set_akid_from_ik(&crt) < 0 || mbedtls_x509write_crt_set_subject_key_identifier(&crt) != 0 ||
        mbedtls_x509write_crt_set_basic_constraints(&crt, 0, -1) != 0 ||
        mbedtls_x509write_crt_set_key_usage(&crt, MBEDTLS_X509_KU_DIGITAL_SIGNATURE) != 0) {
        goto out;
    }
    err = issue(&crt, STORE_ATT_CERT);
    if (err == ESP_OK) {
        ESP_LOGI(TAG, "attestation certificate issued: %s", att_dn);
    }
out:
    mbedtls_x509write_crt_free(&crt);
    mbedtls_pk_free(&pk);
    return err;
}
#endif

esp_err_t epoch_attest_cert(uint8_t *der, size_t cap, size_t *len)
{
#if CONFIG_SECURE_ENABLE_TEE
    if (store_get_blob(STORE_ATT_CERT, der, cap, len) == ESP_OK) {
        return ESP_OK;
    }
    ESP_RETURN_ON_ERROR(issue_attest_cert(), TAG, "attestation certificate");
    return store_get_blob(STORE_ATT_CERT, der, cap, len);
#else
    (void)der;
    (void)cap;
    (void)len;
    return ESP_ERR_NOT_SUPPORTED;
#endif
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
#if CONFIG_SECURE_ENABLE_TEE
    /* An opaque PSA key that names the TEE key; the previous session's reference goes. */
    psa_destroy_key(s_ek_tls);
    s_ek_tls = MBEDTLS_SVC_KEY_ID_INIT;
    esp_ecdsa_opaque_key_t ref = {.curve = ESP_ECDSA_CURVE_SECP256R1, .tee_key_id = PANICOR_TEE_EK_ID};
    psa_key_attributes_t a = PSA_KEY_ATTRIBUTES_INIT;
    psa_set_key_type(&a, PSA_KEY_TYPE_ECC_KEY_PAIR(PSA_ECC_FAMILY_SECP_R1));
    psa_set_key_bits(&a, 256);
    psa_set_key_usage_flags(&a, PSA_KEY_USAGE_SIGN_HASH);
    psa_set_key_algorithm(&a, PSA_ALG_ECDSA(PSA_ALG_SHA_256));
    psa_set_key_lifetime(&a, PSA_KEY_LIFETIME_ESP_ECDSA_VOLATILE);
    psa_status_t st = psa_import_key(&a, (const uint8_t *)&ref, sizeof(ref), &s_ek_tls);
    psa_reset_key_attributes(&a);
    return st == PSA_SUCCESS && mbedtls_pk_wrap_psa(key, s_ek_tls) == 0 ? ESP_OK : ESP_FAIL;
#else
    if (store_get_blob(STORE_EK_KEY, der, sizeof(der), &len) != ESP_OK) {
        return ESP_FAIL;
    }
    int r = mbedtls_pk_parse_key(key, der, len, NULL, 0);
    mbedtls_platform_zeroize(der, sizeof(der));
    return r == 0 ? ESP_OK : ESP_FAIL;
#endif
}
