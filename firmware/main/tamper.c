#include "tamper.h"

#include <stdatomic.h>

#include "board.h"
#include "esp_log.h"
#include "sdkconfig.h"
#include "sensor.h"
#include "store.h"

static const char *TAG = "tamper";
static atomic_bool s_detected;

bool tamper_detected(void)
{
    return atomic_load(&s_detected);
}

/* Latch: remember for good, then stop the sensor path. */
static void latch(const char *why)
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
    sensor_tamper();
}

#if defined(BOARD_HAS_MESH) && CONFIG_PANICOR_TAMPER_MESH

#include "driver/gpio.h"
#include "esp_random.h"
#include "esp_rom_sys.h"
#include "esp_timer.h"
#include "pc_mesh.h"

/* Internal pulls are ~45 kOhm; the line plus pins is well under 100 pF. */
#define SETTLE_US 10

static esp_timer_handle_t s_timer;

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

static void on_timer(void *arg)
{
    (void)arg;
    if (!mesh_intact()) {
        latch("mesh open or shorted");
        esp_timer_stop(s_timer);
    }
}

void tamper_init(void)
{
    if (store_tampered()) {
        latch("flag stored at an earlier boot");
        return;
    }
    /* OUT push-pull at the weakest drive: a short to a rail only draws a few mA. */
    gpio_config_t out = {.pin_bit_mask = 1ULL << BOARD_MESH_OUT, .mode = GPIO_MODE_OUTPUT};
    gpio_config_t in = {.pin_bit_mask = 1ULL << BOARD_MESH_IN, .mode = GPIO_MODE_INPUT,
                        .pull_down_en = GPIO_PULLDOWN_ENABLE};
    if (gpio_config(&out) != ESP_OK || gpio_config(&in) != ESP_OK ||
        gpio_set_drive_capability(BOARD_MESH_OUT, GPIO_DRIVE_CAP_0) != ESP_OK) {
        latch("mesh GPIO setup failed");
        return;
    }
    gpio_set_level(BOARD_MESH_OUT, 0);
    if (!mesh_intact()) {
        latch("mesh open or shorted at boot");
        return;
    }
    const esp_timer_create_args_t args = {.callback = on_timer, .name = "tamper"};
    if (esp_timer_create(&args, &s_timer) != ESP_OK ||
        esp_timer_start_periodic(s_timer, (uint64_t)CONFIG_PANICOR_TAMPER_MESH_PERIOD_MS * 1000) != ESP_OK) {
        latch("mesh timer failed");
        return;
    }
    ESP_LOGI(TAG, "mesh intact, checked every %d ms", CONFIG_PANICOR_TAMPER_MESH_PERIOD_MS);
}

#else

void tamper_init(void)
{
    /* A stored flag still counts, e.g. after a firmware built without the check. */
    if (store_tampered()) {
        latch("flag stored at an earlier boot");
        return;
    }
    ESP_LOGW(TAG, "no tamper mesh on this board or check disabled");
}

#endif
