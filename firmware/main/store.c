#include "store.h"

#include <string.h>

#include "esp_check.h"
#include "nvs.h"
#include "nvs_flash.h"

static const char *TAG = "store";
static const char *NS = "panicor";

static nvs_handle_t s_nvs;

esp_err_t store_init(void)
{
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        /* Only on a fresh or layout-changed partition; a provisioned device never hits this
         * unless NVS was corrupted, and then it is unprovisioned anyway. */
        ESP_RETURN_ON_ERROR(nvs_flash_erase(), TAG, "erase");
        err = nvs_flash_init();
    }
    ESP_RETURN_ON_ERROR(err, TAG, "nvs init");
    return nvs_open(NS, NVS_READWRITE, &s_nvs);
}

static const char *blob_key(store_blob_t which)
{
    static const char *const keys[] = {"cert", "ca", "ekcert", "ekkey"};
    return keys[which];
}

static const char *counter_key(store_counter_t which)
{
    static const char *const keys[] = {"cnt_boot", "cnt_tamp"};
    return keys[which];
}

uint32_t store_counter(store_counter_t which)
{
    uint32_t v = 0;
    nvs_get_u32(s_nvs, counter_key(which), &v);
    return v;
}

uint32_t store_counter_inc(store_counter_t which)
{
    uint32_t v = store_counter(which) + 1;
    if (nvs_set_u32(s_nvs, counter_key(which), v) != ESP_OK || nvs_commit(s_nvs) != ESP_OK) {
        return 0;
    }
    return v;
}

esp_err_t store_reset_counters(void)
{
    for (int i = STORE_CNT_BOOT; i <= STORE_CNT_TAMPER; i++) {
        ESP_RETURN_ON_ERROR(nvs_set_u32(s_nvs, counter_key((store_counter_t)i), 0), TAG, "reset");
    }
    esp_err_t err = nvs_erase_key(s_nvs, "session");
    if (err != ESP_OK && err != ESP_ERR_NVS_NOT_FOUND) {
        return err;
    }
    return nvs_commit(s_nvs);
}

esp_err_t store_get_session(store_session_t *s)
{
    size_t len = sizeof(*s);
    esp_err_t err = nvs_get_blob(s_nvs, "session", s, &len);
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        memset(s, 0, sizeof(*s));
        return ESP_OK;
    }
    return err == ESP_OK && len != sizeof(*s) ? ESP_ERR_INVALID_SIZE : err;
}

esp_err_t store_set_session(const store_session_t *s)
{
    ESP_RETURN_ON_ERROR(nvs_set_blob(s_nvs, "session", s, sizeof(*s)), TAG, "session");
    return nvs_commit(s_nvs);
}

bool store_committed(void)
{
    uint8_t v = 0;
    return nvs_get_u8(s_nvs, "committed", &v) == ESP_OK && v == 1;
}

esp_err_t store_set_committed(void)
{
    ESP_RETURN_ON_ERROR(nvs_set_u8(s_nvs, "committed", 1), TAG, "set");
    return nvs_commit(s_nvs);
}

esp_err_t store_set_blob(store_blob_t which, const uint8_t *der, size_t len)
{
    ESP_RETURN_ON_FALSE(len > 0 && len <= STORE_CERT_MAX, ESP_ERR_INVALID_SIZE, TAG, "size");
    ESP_RETURN_ON_ERROR(nvs_set_blob(s_nvs, blob_key(which), der, len), TAG, "set");
    return nvs_commit(s_nvs);
}

esp_err_t store_get_blob(store_blob_t which, uint8_t *der, size_t cap, size_t *len)
{
    *len = cap;
    return nvs_get_blob(s_nvs, blob_key(which), der, len);
}

esp_err_t store_erase_blob(store_blob_t which)
{
    esp_err_t err = nvs_erase_key(s_nvs, blob_key(which));
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        return ESP_OK;
    }
    ESP_RETURN_ON_ERROR(err, TAG, "erase");
    return nvs_commit(s_nvs);
}

static esp_err_t get_fixed(const char *key, uint8_t *out, size_t want)
{
    size_t len = want;
    esp_err_t err = nvs_get_blob(s_nvs, key, out, &len);
    if (err == ESP_OK && len != want) {
        return ESP_ERR_INVALID_SIZE;
    }
    return err;
}

esp_err_t store_set_host_pin(const uint8_t pin[STORE_PIN_LEN])
{
    ESP_RETURN_ON_ERROR(nvs_set_blob(s_nvs, "hostpin", pin, STORE_PIN_LEN), TAG, "set");
    return nvs_commit(s_nvs);
}

esp_err_t store_get_host_pin(uint8_t pin[STORE_PIN_LEN])
{
    return get_fixed("hostpin", pin, STORE_PIN_LEN);
}

esp_err_t store_set_sw_key(const uint8_t d[32])
{
    ESP_RETURN_ON_ERROR(nvs_set_blob(s_nvs, "swkey", d, 32), TAG, "set");
    return nvs_commit(s_nvs);
}

esp_err_t store_get_sw_key(uint8_t d[32])
{
    return get_fixed("swkey", d, 32);
}

esp_err_t store_set_pubkey(const uint8_t pub[STORE_PUBKEY_LEN])
{
    ESP_RETURN_ON_ERROR(nvs_set_blob(s_nvs, "pubkey", pub, STORE_PUBKEY_LEN), TAG, "set");
    return nvs_commit(s_nvs);
}

esp_err_t store_get_pubkey(uint8_t pub[STORE_PUBKEY_LEN])
{
    return get_fixed("pubkey", pub, STORE_PUBKEY_LEN);
}

esp_err_t store_erase_pubkey(void)
{
    esp_err_t err = nvs_erase_key(s_nvs, "pubkey");
    if (err != ESP_OK && err != ESP_ERR_NVS_NOT_FOUND) {
        return err;
    }
    return nvs_commit(s_nvs);
}

esp_err_t store_set_tampered(void)
{
    ESP_RETURN_ON_ERROR(nvs_set_u8(s_nvs, "tampered", 1), TAG, "set");
    return nvs_commit(s_nvs);
}

bool store_tampered(void)
{
    /* Any stored value counts, so a damaged entry does not read as "not tampered". */
    uint8_t v = 0;
    return nvs_get_u8(s_nvs, "tampered", &v) == ESP_OK;
}
