#include "hostlog.h"

#include <stdarg.h>
#include <stdio.h>
#include <string.h>

#include "esp_log.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "sdkconfig.h"

#define RING 32

static const char *TAG = "hostlog";

static struct {
    pc_log_t e[RING];
    uint32_t head, tail; /* head: next write; tail: next read (monotonic, % RING) */
    uint32_t seq;
    uint16_t dropped;    /* lines lost to a full ring since the last taken entry */
} s;
static portMUX_TYPE s_lock = portMUX_INITIALIZER_UNLOCKED;
static vprintf_like_t s_console;

/* "E (123) tag: text" -> level 'E', text without ANSI colour codes and the newline. */
static void push(const char *line)
{
    pc_log_t e = {0};
    const char *p = line;
    if (p[0] == '\033') { /* colour prefix ESC[0;31m */
        const char *m = strchr(p, 'm');
        p = m ? m + 1 : p;
    }
    e.level = (p[0] == 'E' || p[0] == 'W' || p[0] == 'I' || p[0] == 'D' || p[0] == 'V') && p[1] == ' ' ? (uint8_t)p[0] : '?';
    size_t n = 0;
    for (; *p && n < PC_LOG_TEXT; p++) {
        if (*p == '\033') { /* trailing colour reset */
            break;
        }
        if (*p != '\n' && *p != '\r') {
            e.text[n++] = (uint8_t)*p;
        }
    }
    if (n == 0) {
        return;
    }
    e.len = (uint8_t)n;
    taskENTER_CRITICAL(&s_lock);
    if (s.head - s.tail == RING) {
        s.tail++; /* drop the oldest */
        if (s.dropped < UINT16_MAX) {
            s.dropped++;
        }
    }
    e.seq = s.seq++;
    s.e[s.head % RING] = e;
    s.head++;
    taskEXIT_CRITICAL(&s_lock);
}

static int hook(const char *fmt, va_list ap)
{
    char line[PC_LOG_TEXT + 24];
    va_list copy;
    va_copy(copy, ap);
    int n = vsnprintf(line, sizeof(line), fmt, copy);
    va_end(copy);
    if (n > 0) {
        push(line);
    }
    return s_console ? s_console(fmt, ap) : n;
}

void hostlog_init(void)
{
    vprintf_like_t prev = esp_log_set_vprintf(hook);
#if CONFIG_ESP_CONSOLE_NONE
    (void)prev; /* release: nothing else sees the log */
#else
    s_console = prev;
#endif
    esp_reset_reason_t r = esp_reset_reason();
    if (r == ESP_RST_PANIC || r == ESP_RST_INT_WDT || r == ESP_RST_TASK_WDT || r == ESP_RST_WDT ||
        r == ESP_RST_BROWNOUT || r == ESP_RST_CPU_LOCKUP) {
        ESP_LOGW(TAG, "previous run ended abnormally: reset reason %d", (int)r);
    }
}

bool hostlog_take(pc_log_t *out)
{
    taskENTER_CRITICAL(&s_lock);
    bool have = s.head != s.tail;
    if (have) {
        *out = s.e[s.tail % RING];
        out->dropped = s.dropped;
        s.dropped = 0;
        s.tail++;
    }
    taskEXIT_CRITICAL(&s_lock);
    return have;
}
