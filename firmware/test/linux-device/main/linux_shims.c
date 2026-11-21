/* Functions the ESP-IDF linux target does not provide. */
#include <stdint.h>
#include <time.h>

#include "esp_timer.h"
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
