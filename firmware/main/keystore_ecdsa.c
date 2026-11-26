/* Production backend (ESP32-H2): P-256 key in an eFuse key block, purpose ECDSA_KEY.
 *
 * - GENKEY on a device without such a block draws the key from the TRNG, burns it
 *   (esp_efuse_write_key read-protects the block and write-protects its purpose), keeps
 *   only the public key, and wipes the scalar. This is irreversible; provision.c only calls
 *   it after the host confirmed the burn (docs/protocol.md section 3).
 * - Signing runs in the ECDSA peripheral (CONFIG_MBEDTLS_HARDWARE_ECDSA_SIGN): the mbedTLS
 *   key context only carries the block number.
 * - The H2 cannot export the public key. It is cached in NVS; if NVS was erased, it is
 *   recovered from two hardware signatures (ECDSA public-key recovery).
 * - An existing key is never replaced. */
#include "sdkconfig.h"

#if CONFIG_PANICOR_KEYSTORE_EFUSE_ECDSA

#include <string.h>

#include "ecdsa/ecdsa_alt.h"
#include "esp_check.h"
#include "esp_efuse.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "keystore.h"
#include "mbedtls/ecdsa.h"
#include "mbedtls/platform_util.h"
#include "mbedtls/sha256.h"
#include "rng.h"
#include "store.h"

#if !CONFIG_MBEDTLS_HARDWARE_ECDSA_SIGN
#error "the eFuse ECDSA keystore needs CONFIG_MBEDTLS_HARDWARE_ECDSA_SIGN"
#endif
#if defined(MBEDTLS_USE_PSA_CRYPTO)
#error "MBEDTLS_USE_PSA_CRYPTO bypasses the hardware ECDSA signing path"
#endif

static const char *TAG = "ks-ecdsa";

static bool s_have_block;
static esp_efuse_block_t s_block;

esp_err_t ks_init(void)
{
    s_have_block = esp_efuse_find_purpose(ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY, &s_block);
    if (s_have_block) {
        ESP_LOGI(TAG, "device key in eFuse block %d", (int)s_block);
    } else {
        ESP_LOGW(TAG, "no device key burnt yet");
    }
    return ESP_OK;
}

uint8_t ks_backend(void)
{
    return KS_BACKEND_EFUSE_ECDSA;
}

bool ks_generate_irreversible(void)
{
    return true;
}

bool ks_has_key(void)
{
    return s_have_block;
}

void ks_serial(uint8_t out[KS_SERIAL_LEN])
{
    if (esp_read_mac(out, ESP_MAC_BASE) != ESP_OK) {
        memset(out, 0, KS_SERIAL_LEN);
    }
}

esp_err_t ks_tls_key(mbedtls_pk_context *pk)
{
    ESP_RETURN_ON_FALSE(s_have_block, ESP_ERR_INVALID_STATE, TAG, "no key");
    esp_ecdsa_pk_conf_t conf = {.grp_id = MBEDTLS_ECP_DP_SECP256R1, .efuse_block = (uint8_t)s_block};
    /* set_pk_context (not just load_pk_context): TLS 1.3 needs the curve in the context. */
    int r = esp_ecdsa_set_pk_context(pk, &conf);
    ESP_RETURN_ON_FALSE(r == 0, ESP_FAIL, TAG, "esp_ecdsa_set_pk_context: %d", r);
    return ESP_OK;
}

/* One hardware signature over SHA-256(msg). */
static esp_err_t hw_sign(const char *msg, uint8_t hash[32], mbedtls_mpi *r, mbedtls_mpi *s)
{
    if (mbedtls_sha256((const unsigned char *)msg, strlen(msg), hash, 0) != 0) {
        return ESP_FAIL;
    }
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    esp_err_t err = ks_tls_key(&pk);
    if (err == ESP_OK) {
        mbedtls_ecp_keypair *kp = mbedtls_pk_ec(pk);
        int ret = mbedtls_ecdsa_sign(&kp->MBEDTLS_PRIVATE(grp), r, s, &kp->MBEDTLS_PRIVATE(d), hash, 32,
                                     rng_mbedtls, NULL);
        err = ret == 0 ? ESP_OK : ESP_FAIL;
    }
    mbedtls_pk_free(&pk);
    return err;
}

static bool verifies(mbedtls_ecp_group *grp, const mbedtls_ecp_point *q, const uint8_t hash[32],
                     const mbedtls_mpi *r, const mbedtls_mpi *s)
{
    return mbedtls_ecdsa_verify(grp, hash, 32, q, r, s) == 0;
}

/* Point with x = r and the given y parity (P-256: p ≡ 3 mod 4, so y = rhs^((p+1)/4)). */
static int point_from_x(mbedtls_ecp_group *grp, const mbedtls_mpi *x, int odd, mbedtls_ecp_point *pt)
{
    mbedtls_mpi rhs, t, e, y;
    mbedtls_mpi_init(&rhs);
    mbedtls_mpi_init(&t);
    mbedtls_mpi_init(&e);
    mbedtls_mpi_init(&y);
    uint8_t buf[65];
    int ret;
    /* rhs = x^3 - 3x + b mod p */
    MBEDTLS_MPI_CHK(mbedtls_mpi_mul_mpi(&t, x, x));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mod_mpi(&t, &t, &grp->P));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mul_mpi(&rhs, &t, x));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mul_int(&t, x, 3));
    MBEDTLS_MPI_CHK(mbedtls_mpi_sub_mpi(&rhs, &rhs, &t));
    MBEDTLS_MPI_CHK(mbedtls_mpi_add_mpi(&rhs, &rhs, &grp->B));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mod_mpi(&rhs, &rhs, &grp->P));
    /* y = rhs^((p+1)/4) mod p */
    MBEDTLS_MPI_CHK(mbedtls_mpi_add_int(&e, &grp->P, 1));
    MBEDTLS_MPI_CHK(mbedtls_mpi_shift_r(&e, 2));
    MBEDTLS_MPI_CHK(mbedtls_mpi_exp_mod(&y, &rhs, &e, &grp->P, NULL));
    if (mbedtls_mpi_get_bit(&y, 0) != odd) {
        MBEDTLS_MPI_CHK(mbedtls_mpi_sub_mpi(&y, &grp->P, &y));
    }
    buf[0] = 0x04;
    MBEDTLS_MPI_CHK(mbedtls_mpi_write_binary(x, buf + 1, 32));
    MBEDTLS_MPI_CHK(mbedtls_mpi_write_binary(&y, buf + 33, 32));
    MBEDTLS_MPI_CHK(mbedtls_ecp_point_read_binary(grp, pt, buf, sizeof(buf)));
    /* Fails if rhs had no square root, i.e. r is not the x of a curve point. */
    MBEDTLS_MPI_CHK(mbedtls_ecp_check_pubkey(grp, pt));
cleanup:
    mbedtls_mpi_free(&rhs);
    mbedtls_mpi_free(&t);
    mbedtls_mpi_free(&e);
    mbedtls_mpi_free(&y);
    return ret;
}

/* Q = r^-1 (s·R - e·G) for each R with x(R) = r; keep the one that also verifies sig 2. */
static esp_err_t recover_pubkey(uint8_t pub[KS_PUBKEY_LEN])
{
    mbedtls_ecp_group grp;
    mbedtls_ecp_point R, Q;
    mbedtls_mpi r1, s1, r2, s2, e, rinv, u1, u2;
    mbedtls_ecp_group_init(&grp);
    mbedtls_ecp_point_init(&R);
    mbedtls_ecp_point_init(&Q);
    mbedtls_mpi *all[] = {&r1, &s1, &r2, &s2, &e, &rinv, &u1, &u2};
    for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++) {
        mbedtls_mpi_init(all[i]);
    }
    uint8_t h1[32], h2[32];
    esp_err_t err = ESP_FAIL;
    int ret = 0;
    if (hw_sign("panicor public key recovery 1", h1, &r1, &s1) != ESP_OK ||
        hw_sign("panicor public key recovery 2", h2, &r2, &s2) != ESP_OK) {
        goto cleanup;
    }
    MBEDTLS_MPI_CHK(mbedtls_ecp_group_load(&grp, MBEDTLS_ECP_DP_SECP256R1));
    MBEDTLS_MPI_CHK(mbedtls_mpi_read_binary(&e, h1, 32));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mod_mpi(&e, &e, &grp.N));
    MBEDTLS_MPI_CHK(mbedtls_mpi_inv_mod(&rinv, &r1, &grp.N));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mul_mpi(&u1, &s1, &rinv));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mod_mpi(&u1, &u1, &grp.N));
    MBEDTLS_MPI_CHK(mbedtls_mpi_sub_mpi(&u2, &grp.N, &e));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mul_mpi(&u2, &u2, &rinv));
    MBEDTLS_MPI_CHK(mbedtls_mpi_mod_mpi(&u2, &u2, &grp.N));
    for (int odd = 0; odd <= 1; odd++) {
        if (point_from_x(&grp, &r1, odd, &R) != 0 || mbedtls_ecp_muladd(&grp, &Q, &u1, &R, &u2, &grp.G) != 0) {
            continue;
        }
        if (verifies(&grp, &Q, h1, &r1, &s1) && verifies(&grp, &Q, h2, &r2, &s2)) {
            size_t olen = 0;
            MBEDTLS_MPI_CHK(mbedtls_ecp_point_write_binary(&grp, &Q, MBEDTLS_ECP_PF_UNCOMPRESSED, &olen, pub,
                                                           KS_PUBKEY_LEN));
            err = olen == KS_PUBKEY_LEN ? ESP_OK : ESP_FAIL;
            break;
        }
    }
cleanup:
    if (ret != 0) {
        ESP_LOGE(TAG, "public key recovery: mbedtls %d", ret);
    }
    mbedtls_ecp_group_free(&grp);
    mbedtls_ecp_point_free(&R);
    mbedtls_ecp_point_free(&Q);
    for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++) {
        mbedtls_mpi_free(all[i]);
    }
    return err;
}

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    ESP_RETURN_ON_FALSE(s_have_block, ESP_ERR_INVALID_STATE, TAG, "no key");
    if (store_get_pubkey(pub) == ESP_OK) {
        return ESP_OK;
    }
    ESP_LOGW(TAG, "public key not in NVS, recovering it from the eFuse key");
    ESP_RETURN_ON_ERROR(recover_pubkey(pub), TAG, "recovery failed");
    return store_set_pubkey(pub);
}

/* Checks that the burnt key signs for `pub` (catches a wrong byte order at burn time). */
static esp_err_t self_test(const uint8_t pub[KS_PUBKEY_LEN])
{
    mbedtls_ecp_group grp;
    mbedtls_ecp_point q;
    mbedtls_mpi r, s;
    mbedtls_ecp_group_init(&grp);
    mbedtls_ecp_point_init(&q);
    mbedtls_mpi_init(&r);
    mbedtls_mpi_init(&s);
    uint8_t h[32];
    esp_err_t err = ESP_FAIL;
    if (mbedtls_ecp_group_load(&grp, MBEDTLS_ECP_DP_SECP256R1) == 0 &&
        mbedtls_ecp_point_read_binary(&grp, &q, pub, KS_PUBKEY_LEN) == 0 &&
        hw_sign("panicor key self-test", h, &r, &s) == ESP_OK && verifies(&grp, &q, h, &r, &s)) {
        err = ESP_OK;
    }
    mbedtls_ecp_group_free(&grp);
    mbedtls_ecp_point_free(&q);
    mbedtls_mpi_free(&r);
    mbedtls_mpi_free(&s);
    return err;
}

static esp_efuse_block_t free_block(void)
{
    /* KEY5 (BLOCK9) cannot hold an ECDSA key on the H2 (SOC_EFUSE_BLOCK9_KEY_PURPOSE_QUIRK). */
    for (esp_efuse_block_t b = EFUSE_BLK_KEY0; b < EFUSE_BLK_KEY5; b++) {
        if (esp_efuse_key_block_unused(b)) {
            return b;
        }
    }
    return EFUSE_BLK_KEY_MAX;
}

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
    if (s_have_block) {
        return ks_public_key(pub); /* never replace a burnt key */
    }
    esp_efuse_block_t blk = free_block();
    ESP_RETURN_ON_FALSE(blk != EFUSE_BLK_KEY_MAX, ESP_ERR_NOT_FOUND, TAG, "no free eFuse key block");

    mbedtls_ecp_group grp;
    mbedtls_ecp_point q;
    mbedtls_mpi d;
    mbedtls_ecp_group_init(&grp);
    mbedtls_ecp_point_init(&q);
    mbedtls_mpi_init(&d);
    uint8_t be[32], le[32];
    size_t olen = 0;
    esp_err_t err = ESP_FAIL;
    if (mbedtls_ecp_group_load(&grp, MBEDTLS_ECP_DP_SECP256R1) == 0 &&
        mbedtls_ecp_gen_keypair(&grp, &d, &q, rng_mbedtls, NULL) == 0 && mbedtls_mpi_write_binary(&d, be, 32) == 0 &&
        mbedtls_ecp_point_write_binary(&grp, &q, MBEDTLS_ECP_PF_UNCOMPRESSED, &olen, pub, KS_PUBKEY_LEN) == 0 &&
        olen == KS_PUBKEY_LEN) {
        /* The ECDSA peripheral reads the key little-endian. */
        for (size_t i = 0; i < 32; i++) {
            le[i] = be[31 - i];
        }
        /* Public key first: if the burn succeeds and the device then loses power, the key is
         * still usable. */
        err = store_set_pubkey(pub);
        if (err == ESP_OK) {
            ESP_LOGW(TAG, "burning the device key into eFuse block %d (irreversible)", (int)blk);
            err = esp_efuse_write_key(blk, ESP_EFUSE_KEY_PURPOSE_ECDSA_KEY, le, sizeof(le));
        }
    }
    mbedtls_platform_zeroize(be, sizeof(be));
    mbedtls_platform_zeroize(le, sizeof(le));
    mbedtls_mpi_free(&d);
    mbedtls_ecp_point_free(&q);
    mbedtls_ecp_group_free(&grp);
    ESP_RETURN_ON_ERROR(err, TAG, "generate/burn key");

    s_have_block = true;
    s_block = blk;
    if (self_test(pub) != ESP_OK) {
        /* The block is used up; recover what the hardware really holds and report. */
        ESP_LOGE(TAG, "burnt key does not match the generated public key, recovering");
        ESP_RETURN_ON_ERROR(recover_pubkey(pub), TAG, "recovery failed");
        ESP_RETURN_ON_ERROR(store_set_pubkey(pub), TAG, "store recovered public key");
    }
    return ESP_OK;
}

#endif
