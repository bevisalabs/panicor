/* STATUS security flags (docs/protocol.md, STATUS `flags`) from the chip's eFuse values.
 * Portable C, host-tested; secinfo.c reads the eFuses. Each flag is set only when the
 * eFuses make it permanent, with the same definitions as the host's enrolment check
 * (`SecurityReport::release_gaps`, panicor-proto prov.rs). */
#pragma once

#include <stdbool.h>
#include <stdint.h>

typedef struct {
    bool tamper_marker;               /* "TMPR" in BLOCK3 */
    bool secure_boot_en;
    uint8_t crypt_cnt_set;            /* SPI_BOOT_CRYPT_CNT bits set */
    uint8_t crypt_cnt_width;          /* its width (3 on the ESP32-C5) */
    bool wr_dis_crypt_cnt;            /* CRYPT_CNT write-protected */
    bool dis_download_manual_encrypt;
    bool dis_pad_jtag, dis_usb_jtag;
    uint8_t soft_dis_jtag_set;        /* SOFT_DIS_JTAG bits set: odd = disabled */
    bool dis_download_mode, enable_security_download;
    bool efuse_identity;              /* the identity key lives in an eFuse key block */
} pc_efuse_view_t;

/* PC_STATE_FLAG_* except UPDATE_PENDING (update state, not eFuses). */
uint16_t pc_security_flags(const pc_efuse_view_t *e);
