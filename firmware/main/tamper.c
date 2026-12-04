#include "tamper.h"

#include <stdatomic.h>

#include "board.h"
#include "esp_log.h"
#include "soc/soc_caps.h"
#include "sdkconfig.h"
#include "sensor.h"
#include "store.h"

static const char *TAG = "tamper";
static atomic_bool s_detected;

bool tamper_detected(void)
{
    return atomic_load(&s_detected);
}

#if CONFIG_PANICOR_TAMPER_EFUSE_MARKER
#include "esp_efuse.h"
#include "secinfo.h"

/* One-time marker in BLOCK3 (USER_DATA): survives an NVS erase, so a reset device still
 * tells every host that it was tampered with (PLAN.md C14). Only the first 8 bytes are
 * written; the custom-MAC field further up in the block stays zero. */
static void burn_marker(void)
{
    if (secinfo_tamper_marker()) {
        return;
    }
    uint8_t m[8] = {'T', 'M', 'P', 'R', 1, 0, 0, 0};
    esp_err_t err = esp_efuse_write_block(EFUSE_BLK3, m, 0, 8 * sizeof(m));
    if (err == ESP_OK) {
        err = esp_efuse_set_write_protect(EFUSE_BLK3);
    }
    ESP_LOGE(TAG, "eFuse tamper marker: %s", esp_err_to_name(err));
}
#endif

/* Latch: remember for good, then stop the sensor path. `new_event`: detected now (counted
 * and marked), not just the flag of an earlier boot. */
static void latch(const char *why, bool new_event)
{
    if (atomic_exchange(&s_detected, true)) {
        return;
    }
    ESP_LOGE(TAG, "tamper detected (%s)", why);
    esp_err_t err = store_tampered() ? ESP_OK : store_set_tampered();
    if (err != ESP_OK) {
        /* Still latched for this boot; the next boot checks the mesh again. */
        ESP_LOGE(TAG, "storing the flag failed: %s", esp_err_to_name(err));
    }
    if (new_event) {
        store_counter_inc(STORE_CNT_TAMPER);
#if CONFIG_PANICOR_TAMPER_EFUSE_MARKER
        burn_marker();
#endif
    }
    sensor_tamper();
}

#if defined(BOARD_HAS_MESH) && CONFIG_PANICOR_TAMPER_MESH

#include "driver/gpio.h"
#include "esp_random.h"
#include "esp_rom_sys.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "pc_mesh.h"

/* Internal pulls are ~45 kOhm; the line plus pins is well under 100 pF. */
#define SETTLE_US 10

/* Its own task, not an esp_timer callback: latching writes NVS and eFuses, logs and waits for
 * the sensor's lock, which must not hold up the esp_timer task (and with it every other timer,
 * e.g. the update's rollback timer). Above the link task (5): the period holds under load. */
#define MESH_TASK_PRIORITY 7
#define MESH_TASK_STACK 4096

static void io_drive(void *ctx, int level)
{
    (void)ctx;
    gpio_set_level(BOARD_MESH_OUT, (uint32_t)level);
}

static void io_pull(void *ctx, int level)
{
    (void)ctx;
    gpio_set_pull_mode(BOARD_MESH_IN, level ? GPIO_PULLUP_ONLY : GPIO_PULLDOWN_ONLY);
}

static int io_read(void *ctx)
{
    (void)ctx;
    return gpio_get_level(BOARD_MESH_IN);
}

static void io_settle(void *ctx)
{
    (void)ctx;
    esp_rom_delay_us(SETTLE_US);
}

static const pc_mesh_io_t s_io = {NULL, io_drive, io_pull, io_read, io_settle};

static bool mesh_intact(void)
{
    return pc_mesh_verify(&s_io, esp_random(), esp_random());
}

static void mesh_task(void *arg)
{
    (void)arg;
    TickType_t last = xTaskGetTickCount();
    for (;;) {
        vTaskDelayUntil(&last, pdMS_TO_TICKS(CONFIG_PANICOR_TAMPER_MESH_PERIOD_MS));
        if (!mesh_intact()) {
            latch("mesh open or shorted", true);
            vTaskDelete(NULL);
        }
    }
}

void tamper_init(void)
{
    if (store_tampered()) {
        latch("flag stored at an earlier boot", false);
        return;
    }
    /* OUT push-pull at the weakest drive: a short to a rail only draws a few mA. */
    gpio_config_t out = {.pin_bit_mask = 1ULL << BOARD_MESH_OUT, .mode = GPIO_MODE_OUTPUT};
    gpio_config_t in = {.pin_bit_mask = 1ULL << BOARD_MESH_IN, .mode = GPIO_MODE_INPUT,
                        .pull_down_en = GPIO_PULLDOWN_ENABLE,
#if SOC_GPIO_SUPPORT_PIN_HYS_FILTER
                        .hys_ctrl_mode = GPIO_HYS_SOFT_ENABLE, /* C45: input hysteresis */
#endif
    };
    if (gpio_config(&out) != ESP_OK || gpio_config(&in) != ESP_OK ||
        gpio_set_drive_capability(BOARD_MESH_OUT, GPIO_DRIVE_CAP_0) != ESP_OK) {
        latch("mesh GPIO setup failed", false);
        return;
    }
    gpio_set_level(BOARD_MESH_OUT, 0);
    if (!mesh_intact()) {
        latch("mesh open or shorted at boot", true);
        return;
    }
    if (xTaskCreate(mesh_task, "tamper", MESH_TASK_STACK, NULL, MESH_TASK_PRIORITY, NULL) != pdPASS) {
        latch("mesh task failed", false);
        return;
    }
    ESP_LOGI(TAG, "mesh intact, checked every %d ms", CONFIG_PANICOR_TAMPER_MESH_PERIOD_MS);
}

#else

void tamper_init(void)
{
    /* A stored flag still counts, e.g. after a firmware built without the check. */
    if (store_tampered()) {
        latch("flag stored at an earlier boot", false);
        return;
    }
    ESP_LOGW(TAG, "no tamper mesh on this board or check disabled");
}

#endif
