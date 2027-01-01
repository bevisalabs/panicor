/* Control side of the fake BNO08x driver (fake_bno08x.c) for test_sensor.c. */
#pragma once
#include <stddef.h>
#include <stdint.h>
#include "esp_err.h"

typedef struct {
    int resets, standbys, enables;
} fake_bno_counts_t;

void fake_bno_counts(fake_bno_counts_t *out);
/* Results of the next calls (sticky until changed). */
void fake_bno_set_results(esp_err_t reset, esp_err_t enable, esp_err_t standby);
/* bno08x_standby() takes `ms` before it answers. */
void fake_bno_standby_delay(int ms);
/* Closed: bno08x_reset() blocks until it is opened again. */
void fake_bno_gate(int open);
/* Wait up to `ms` until bno08x_reset() was entered `n` times in total. */
int fake_bno_wait_resets(int n, int ms);
/* Queue a packet for bno08x_read() (channel, cargo), or an error result. */
void fake_bno_push(uint8_t channel, const uint8_t *cargo, size_t len);
void fake_bno_push_error(esp_err_t err);
void fake_bno_flush(void);
/* The sensor's user record (label) and how often it was written. */
void fake_bno_set_label(const uint32_t words[4], size_t n);
/* The part number the next reset reports (product ID). */
void fake_bno_set_part(uint32_t part);
/* The fake store: committed or not (clears the pinned sensor identity). */
#include <stdbool.h>
void fake_store_set_committed(bool c);
int fake_bno_label_writes(void);
