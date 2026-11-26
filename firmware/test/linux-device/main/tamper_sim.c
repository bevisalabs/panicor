/* tamper.h for the Linux build. Environment: PANICOR_SIM_TAMPER - when a file exists at this
 * path, the mesh counts as cut (polled every 50 ms). Latching matches main/tamper.c: the flag
 * is stored in NVS and sensor_tamper() is called. */
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sensor.h"
#include "store.h"
#include "tamper.h"

static const char *TAG = "tamper-sim";
static atomic_bool s_detected;

bool tamper_detected(void)
{
    return atomic_load(&s_detected);
}

static void latch(const char *why)
{
    if (atomic_exchange(&s_detected, true)) {
        return;
    }
    ESP_LOGE(TAG, "tamper detected (%s)", why);
    if (!store_tampered() && store_set_tampered() != ESP_OK) {
        ESP_LOGE(TAG, "storing the flag failed");
    }
    if (strcmp(why, "mesh open or shorted") == 0) {
        store_counter_inc(STORE_CNT_TAMPER);
    }
    sensor_tamper();
}

static void poll_task(void *arg)
{
    (void)arg;
    const char *p = getenv("PANICOR_SIM_TAMPER");
    for (;;) {
        if (p && access(p, F_OK) == 0) {
            latch("mesh open or shorted");
            vTaskDelete(NULL);
        }
        vTaskDelay(pdMS_TO_TICKS(50));
    }
}

void tamper_init(void)
{
    if (store_tampered()) {
        latch("flag stored at an earlier boot");
        return;
    }
    xTaskCreate(poll_task, "tamper", 2048, NULL, 4, NULL);
}
