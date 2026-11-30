/* Portable BNO08x SPI protocol driver: transactions, reset, standby, product ID, set feature.
 *
 * The hardware access (GPIOs, SPI transfer, H_INTN wait, time) is passed in as callbacks, so
 * the same code runs on the ESP32 (bno08x.c) and against an emulated sensor in the host unit
 * tests (components/panicor_core/test/test_bno.c). Portable C, no ESP-IDF headers. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "bno08x_proto.h"

#ifdef __cplusplus
extern "C" {
#endif

enum { BNOC_OK = 0, BNOC_TIMEOUT = -1, BNOC_IO = -2, BNOC_BAD_RESPONSE = -3, BNOC_TOO_LARGE = -4 };

#define BNOC_XFER_MAX (SHTP_HEADER_LEN + SHTP_MAX_CARGO)

typedef struct {
    void *ctx;
    void (*cs)(void *ctx, int level);
    void (*wake)(void *ctx, int level); /* PS0/WAKE */
    void (*rst)(void *ctx, int level);  /* NRST; NULL if there is none (software reset) */
    /* Wait until H_INTN is low (true) or the timeout passed (false). */
    bool (*wait_intn)(void *ctx, uint32_t timeout_ms);
    /* Full-duplex SPI transfer of `len` bytes; 0 on success. */
    int (*xfer)(void *ctx, const uint8_t *tx, uint8_t *rx, size_t len);
    void (*delay_us)(void *ctx, uint32_t us);
    void (*delay_ms)(void *ctx, uint32_t ms);
    uint32_t (*now_ms)(void *ctx);
} bnoc_io_t;

typedef struct {
    uint8_t reset_cause; /* 1 power-on, 2 internal, 3 watchdog, 4 external, 5 other */
    uint8_t sw_major, sw_minor;
    uint32_t sw_part, sw_build;
    uint16_t sw_patch;
} bno08x_product_id_t;

typedef struct {
    bnoc_io_t io;
    uint8_t tx_seq[6];
    uint8_t *txbuf; /* BNOC_XFER_MAX bytes each, provided by the port (DMA-capable on ESP32) */
    uint8_t *rxbuf;
    /* The last FRS write response status (-1: none), for diagnosis. */
    int last_frs_status;
} bnoc_t;

/* Wait up to `timeout_ms` for H_INTN and read one packet (cargo truncated to `cap`). */
int bnoc_read(bnoc_t *b, uint32_t timeout_ms, shtp_header_t *hdr, uint8_t *cargo, size_t cap, size_t *cargo_len);

/* Reset (NRST pulse, or drain + SHTP reset command without NRST), wait for "reset
 * complete", read the product ID. */
int bnoc_reset(bnoc_t *b, bno08x_product_id_t *id);

/* Stop the sensor until the next reset: NRST held low, or drain + SHTP sleep command. */
int bnoc_standby(bnoc_t *b);

int bnoc_enable_report(bnoc_t *b, uint8_t report_id, uint32_t interval_us);

/* Read FRS record `type` (SH2_FRS_*), at most `cap` words. BNOC_OK with `*n` words (0: the
 * record is empty), BNOC_BAD_RESPONSE for an unknown type or a device error. Other packets
 * meanwhile are dropped. */
int bnoc_frs_read(bnoc_t *b, uint16_t type, uint32_t *words, size_t cap, size_t *n);

/* Write FRS record `type` with `n` words (1..64). Takes effect after the next reset of the
 * sensor. BNOC_BAD_RESPONSE when the sensor refuses (read-only, full, busy, failed). */
int bnoc_frs_write(bnoc_t *b, uint16_t type, const uint32_t *words, size_t n);

#ifdef __cplusplus
}
#endif
