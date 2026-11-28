/* USB link (USB-Serial-JTAG, CDC-ACM) and link-frame I/O for the single link task.
 *
 * The link task is the only consumer. It sleeps on its task notification, which is given by
 * received bytes, by a USB disconnect and by usb_link_wake() (sensor events), so one wait
 * covers all sources.
 *
 * USB-Serial-JTAG is fixed-function: the device does not see DTR or the host opening and
 * closing the port, only whether the USB host is present (SOF frames). A new HELLO always
 * restarts the protocol (docs/protocol.md section 1). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "pc_link.h"

typedef enum {
    USB_LINK_FRAME = 0,   /* *frame holds a complete link frame */
    USB_LINK_TIMEOUT,     /* deadline reached */
    USB_LINK_WOKEN,       /* usb_link_wake() was called (no frame) */
    USB_LINK_HANGUP,      /* USB disconnected (or input overflowed) since usb_link_reset() */
} usb_link_result_t;

/* Install the USB-Serial-JTAG driver. `consumer` is the task that calls the receive
 * functions; it must call this itself, before any other usb_link function except
 * usb_link_wake() (a no-op until then). */
esp_err_t usb_link_init(TaskHandle_t consumer);

/* Forget buffered input and any pending hangup/wake; restart frame sync. */
void usb_link_reset(void);

#define USB_LINK_FOREVER portMAX_DELAY

/* Wait until `deadline` (absolute tick count, or USB_LINK_FOREVER) for one frame. */
usb_link_result_t usb_link_recv(TickType_t deadline, const pc_frame_t **frame);

/* Wake the consumer from another task (e.g. a detection state change). */
void usb_link_wake(void);

/* True while a USB host is connected. */
bool usb_link_connected(void);

/* Send one frame. Fails when the host is gone or does not read within `timeout`. */
esp_err_t usb_link_send(uint8_t kind, const uint8_t *payload, size_t len, TickType_t timeout);

/* Number of malformed link headers skipped so far (diagnostics). */
uint32_t usb_link_errors(void);
