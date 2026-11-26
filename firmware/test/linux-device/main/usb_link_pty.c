/* usb_link.h over a pty for the Linux build.
 *
 * Environment: PANICOR_PTY_LINK - a symlink to the pty slave is created at this path.
 *
 * The device keeps its own slave fd open so the tty survives host reconnects; that fd also
 * keeps TIOCEXCL set after a host closes, so it is cleared while polling (as in
 * host/crates/panicor-sim). A pty has no DTR: hangups are not reported, a new HELLO ends
 * the previous mode instead. */
#include <errno.h>
#include <fcntl.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <termios.h>
#include <unistd.h>

#include "esp_check.h"
#include "esp_log.h"
#include "esp_private/partition_linux.h"
#include "usb_link.h"

static const char *TAG = "usb-pty";

static int s_master = -1;
static int s_slave = -1;
static atomic_bool s_woken;
static pc_link_rx_t s_parser;
static pc_frame_t s_frame;

esp_err_t usb_link_init(TaskHandle_t consumer)
{
    (void)consumer;
    /* The emulated flash lives in an mkstemp file; unlink it now that it is mapped (not a
     * persistent PANICOR_SIM_FLASH file, see linux_shims.c). */
    if (!getenv("PANICOR_SIM_FLASH")) {
        unlink(esp_partition_get_file_mmap_ctrl_act()->flash_file_name);
    }

    const char *link = getenv("PANICOR_PTY_LINK");
    ESP_RETURN_ON_FALSE(link, ESP_ERR_INVALID_ARG, TAG, "PANICOR_PTY_LINK not set");
    s_master = posix_openpt(O_RDWR | O_NOCTTY | O_NONBLOCK);
    ESP_RETURN_ON_FALSE(s_master >= 0 && grantpt(s_master) == 0 && unlockpt(s_master) == 0, ESP_FAIL, TAG, "openpt");
    const char *slave = ptsname(s_master);
    s_slave = open(slave, O_RDWR | O_NOCTTY);
    ESP_RETURN_ON_FALSE(s_slave >= 0, ESP_FAIL, TAG, "open slave");
    struct termios t;
    tcgetattr(s_slave, &t);
    cfmakeraw(&t);
    tcsetattr(s_slave, TCSANOW, &t);
    unlink(link);
    ESP_RETURN_ON_FALSE(symlink(slave, link) == 0, ESP_FAIL, TAG, "symlink %s", link);
    pc_link_rx_init(&s_parser);
    ESP_LOGI(TAG, "device at %s -> %s", link, slave);
    return ESP_OK;
}

void usb_link_reset(void)
{
    tcflush(s_slave, TCOFLUSH);
    pc_link_rx_init(&s_parser);
    atomic_store(&s_woken, false);
}

void usb_link_wake(void)
{
    atomic_store(&s_woken, true);
}

bool usb_link_connected(void)
{
    return true;
}

uint32_t usb_link_errors(void)
{
    return s_parser.errors;
}

usb_link_result_t usb_link_recv(TickType_t deadline, const pc_frame_t **frame)
{
    for (;;) {
        uint8_t buf[256];
        ssize_t n;
        /* One byte at a time through the parser; unread input stays in the pty. */
        while ((n = read(s_master, buf, 1)) == 1) {
            if (pc_link_rx_byte(&s_parser, &s_frame, buf[0])) {
                *frame = &s_frame;
                return USB_LINK_FRAME;
            }
        }
        if (atomic_exchange(&s_woken, false)) {
            return USB_LINK_WOKEN;
        }
        ioctl(s_slave, TIOCNXCL);
        TickType_t now = xTaskGetTickCount();
        if (deadline != USB_LINK_FOREVER && (int32_t)(deadline - now) <= 0) {
            return USB_LINK_TIMEOUT;
        }
        vTaskDelay(1);
    }
}

esp_err_t usb_link_send(uint8_t kind, const uint8_t *payload, size_t len, TickType_t timeout)
{
    static uint8_t buf[PC_LINK_HEADER_LEN + PC_LINK_MAX_PAYLOAD];
    size_t n = pc_link_encode(kind, payload, len, buf, sizeof(buf));
    ESP_RETURN_ON_FALSE(n, ESP_ERR_INVALID_SIZE, TAG, "frame too large");
    TickType_t end = xTaskGetTickCount() + timeout;
    size_t off = 0;
    while (off < n) {
        ssize_t w = write(s_master, buf + off, n - off);
        if (w > 0) {
            off += (size_t)w;
            continue;
        }
        /* EINTR: the FreeRTOS POSIX port switches tasks with signals. */
        if (w < 0 && errno != EAGAIN && errno != EINTR) {
            ESP_LOGW(TAG, "write: %s", strerror(errno));
            return ESP_FAIL;
        }
        if ((int32_t)(end - xTaskGetTickCount()) <= 0) {
            return ESP_ERR_TIMEOUT;
        }
        vTaskDelay(1);
    }
    return ESP_OK;
}
