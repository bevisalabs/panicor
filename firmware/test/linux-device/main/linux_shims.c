/* Functions the ESP-IDF linux target does not provide, and the persistent flash option.
 *
 * PANICOR_SIM_FLASH (a file path): use this file as the emulated flash instead of a fresh
 * temporary file, so NVS (provisioning, epoch key, counters, tamper flag) survives restarts.
 * Create it with sim_flash.py; erasing its nvs partition is a "download mode" NVS erase. */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "esp_private/partition_linux.h"
#include "esp_timer.h"

/* Before app_main: the flash file is mapped on the first partition access (nvs_flash_init). */
__attribute__((constructor)) static void sim_flash_file(void)
{
    const char *p = getenv("PANICOR_SIM_FLASH");
    if (p) {
        esp_partition_file_mmap_ctrl_t *in = esp_partition_get_file_mmap_ctrl_input();
        strncpy(in->flash_file_name, p, sizeof(in->flash_file_name) - 1);
        in->remove_dump = false;
    }
}
#include "mbedtls/platform_time.h"

int64_t esp_timer_get_time(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000 + ts.tv_nsec / 1000;
}

mbedtls_ms_time_t mbedtls_ms_time(void)
{
    return (mbedtls_ms_time_t)(esp_timer_get_time() / 1000);
}
