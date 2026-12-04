/* USB-Serial-JTAG transport with an IRAM-safe interrupt handler (PLAN.md C46).
 *
 * WORKAROUND — replace with ESP-IDF's usb_serial_jtag driver once ESP-TEE no longer hands
 * masked interrupts to the app (docs/ESP32-C5-TEE-KB.md section 9b, upstream issue). Under
 * ESP-TEE the TEE delivers an app interrupt even while ESP-IDF has masked it for a flash
 * write (cache off); ESP-IDF's driver keeps its handler in flash (hard-coded), so a USB
 * interrupt during a flash write executes garbage. This module's handler and everything it
 * calls lie in IRAM/DRAM.
 *
 * Bonus over the ESP-IDF driver: real flow control. When the receive buffer is nearly full
 * the handler leaves the packet in the hardware FIFO and masks the receive interrupt, so the
 * hardware NAKs the host instead of dropping bytes; usj_read() re-arms it.
 * One reader task and one writer task at a time. */
#pragma once

#include <stdbool.h>
#include <stddef.h>

#include "esp_err.h"
#include "freertos/FreeRTOS.h"

esp_err_t usj_init(size_t rx_size, size_t tx_size);
/* Up to `len` received bytes; waits up to `wait` for the first. Returns the count (0: none). */
size_t usj_read(void *buf, size_t len, TickType_t wait);
/* Queues `len` bytes; returns how many were queued before `wait` ran out. */
size_t usj_write(const void *buf, size_t len, TickType_t wait);
