/* ATECC608B Trust&Go / TrustFLEX: slot 0 holds a P-256 key generated inside the chip at the
 * factory; the configuration and data zones are locked by Microchip. Nothing here writes to
 * the chip, so no irreversible step exists in this backend. */
#include "sdkconfig.h"

#if CONFIG_PANICOR_KEYSTORE_ATECC608

#include <string.h>

#include "board.h"
#include "cryptoauthlib.h"
#include "esp_check.h"
#include "esp_log.h"
#include "keystore.h"
#include "mbedtls/atca_mbedtls_wrap.h"

_Static_assert(CONFIG_ATCA_I2C_SDA_PIN == BOARD_SE_SDA && CONFIG_ATCA_I2C_SCL_PIN == BOARD_SE_SCL,
               "sdkconfig ATCA_I2C pins must match board.h");

static const char *TAG = "ks-atecc";
#define SLOT 0

static bool s_ready;
static uint8_t s_serial[ATCA_SERIAL_NUM_SIZE];

esp_err_t ks_init(void)
{
    ATCA_STATUS st = atcab_init(&cfg_ateccx08a_i2c_default);
    ESP_RETURN_ON_FALSE(st == ATCA_SUCCESS, ESP_FAIL, TAG, "atcab_init: 0x%02x", st);
    st = atcab_read_serial_number(s_serial);
    ESP_RETURN_ON_FALSE(st == ATCA_SUCCESS, ESP_FAIL, TAG, "serial: 0x%02x", st);

    bool cfg_locked = false, data_locked = false;
    st = atcab_is_config_locked(&cfg_locked);
    if (st == ATCA_SUCCESS) {
        st = atcab_is_data_locked(&data_locked);
    }
    ESP_RETURN_ON_FALSE(st == ATCA_SUCCESS, ESP_FAIL, TAG, "lock state: 0x%02x", st);
    /* A pre-provisioned part is always locked. An unlocked chip is a blank TrustCUSTOM part
     * or a counterfeit; its slot 0 is not a protected key. */
    ESP_RETURN_ON_FALSE(cfg_locked && data_locked, ESP_ERR_INVALID_STATE, TAG,
                        "secure element not locked (blank part?) - refusing to use it");
    s_ready = true;
    return ESP_OK;
}

uint8_t ks_backend(void)
{
    return KS_BACKEND_ATECC608;
}

bool ks_generate_irreversible(void)
{
    return false; /* the factory key is only read, nothing is written */
}

bool ks_has_key(void)
{
    return s_ready;
}

void ks_serial(uint8_t out[KS_SERIAL_LEN])
{
    /* SN[0..1] and SN[8] are fixed by Microchip; SN[2..7] are unique. */
    memcpy(out, s_serial + 2, KS_SERIAL_LEN);
}

esp_err_t ks_public_key(uint8_t pub[KS_PUBKEY_LEN])
{
    ESP_RETURN_ON_FALSE(s_ready, ESP_ERR_INVALID_STATE, TAG, "not ready");
    pub[0] = 0x04;
    ATCA_STATUS st = atcab_get_pubkey(SLOT, pub + 1);
    ESP_RETURN_ON_FALSE(st == ATCA_SUCCESS, ESP_FAIL, TAG, "get_pubkey: 0x%02x", st);
    return ESP_OK;
}

esp_err_t ks_generate(uint8_t pub[KS_PUBKEY_LEN])
{
    return ks_public_key(pub);
}

esp_err_t ks_tls_key(mbedtls_pk_context *pk)
{
    ESP_RETURN_ON_FALSE(s_ready, ESP_ERR_INVALID_STATE, TAG, "not ready");
    /* pk_info with a sign callback that runs ECDSA inside the chip. */
    int r = atca_mbedtls_pk_init(pk, SLOT);
    ESP_RETURN_ON_FALSE(r == 0, ESP_FAIL, TAG, "atca_mbedtls_pk_init: %d", r);
    return ESP_OK;
}

#endif
