# Upstream reports for ESP-IDF (ESP-TEE on the ESP32-C5)

Drafts for https://github.com/espressif/esp-idf/issues (user approved filing, 2026-12-04).
Found on an ESP32-C5 rev v1.0, ESP-IDF release/v6.1 at v6.1.1-382-g1c8a2feb81 (also checked:
no related change on master up to 2026-11-27). Our workarounds are marked "WORKAROUND" in the
code and listed in docs/ESP32-C5-TEE-KB.md; remove them when these are fixed.

## Issue 1 — ESP-TEE hands disabled/masked REE interrupts to the REE (livelock, crash)

**Summary.** In `components/esp_tee/subproject/main/arch/riscv/esp_tee_vectors_clic.S`,
`_tee_ns_intr_handler` selects the lowest set bit of `INTMTX_SEC_STATUS_REG` and delegates
it to U-mode without checking the CLIC enable bit, priority or the REE threshold of that
line. Two consequences while a secure service runs:

1. **Livelock with `ETS_INVALID_INUM`.** ESP-IDF "disables" an interrupt by routing its
   source to `ETS_INVALID_INUM` (line 6) instead of clearing the source. A source that stays
   asserted is then delegated over and over; the REE has no handler for line 6, nothing
   clears the source, the secure service never continues. Real trigger: `spi_hal_init()`
   deliberately sets the GPSPI transfer-done interrupt ("won't fire yet because we
   initialized the SPI interrupt as disabled") — after `spi_bus_initialize()`, every secure
   service taking more than a few µs hangs (also SPI1 flash ops with
   `SECURE_TEE_EXT_FLASH_MEMPROT_SPI1=y`). Measured: line 6 delegated 1,011,318 times in 5 s.
2. **Crash during flash writes.** `esp_intr_noniram_disable()` masks interrupts with handlers
   in flash while the cache is off. The TEE still delegates them; the handler is fetched from
   flash with the cache off → `Illegal instruction` (seen in
   `usb_serial_jtag_isr_handler_default`, which the USJ driver always allocates with flags 0).

**Reproducer.** Custom secure service that busy-waits 20 ms. In the REE:
`spi_bus_initialize(SPI2_HOST, …, SPI_DMA_CH_AUTO)` (or `esp_intr_alloc(src,
ESP_INTR_FLAG_INTRDISABLED, …)` and assert `src`), then call the service → it never returns,
task watchdog shows the PC at `_u2m_switch`. For (2): USB-Serial-JTAG driver installed, host
sending continuously, NVS writes in a loop → illegal instruction in the USJ ISR.

**Expected.** Only enabled REE lines above the REE threshold are delegated, and the
pass-through interrupt does not re-fire for filtered lines.

## Issue 2 — smaller findings

- `esp_efuse_find_purpose()` never returns when called inside the TEE (a custom service).
  Reading `EFUSE_RD_REPEAT_DATA1/2_REG` directly works.
- The TEE writes its log output (and ROM prints) to USB-Serial-JTAG as well, so an
  application protocol on USB-Serial-JTAG is corrupted by TEE log lines; there is no option to
  confine the TEE console to a UART.
- `panic_prepare_frame_from_ctx()` (esp_system, riscv) reads `mstatus`/`mtvec`/`mhartid`
  from U-mode under ESP-TEE → "Illegal instruction" while printing a task-watchdog dump.
- `esp_intr_dump()` reads TEE-owned interrupt registers from the REE → system reset.
- Nested interrupt-management calls (e.g. `esp_intr_disable` from an REE ISR) during a running
  service return -1 silently (`_svc_call_reject`); drivers ignore the return value.
- ESP-TEE's brownout handler (`esp_tee/subproject/main/common/brownout.c`) skips the XMC
  flash reset ("TODO: Support for resetting the flash during brownout") although
  `SPI_FLASH_BROWNOUT_RESET_XMC` forces interrupt mode for exactly that; a brownout during
  an erase/program leaves the flash mid-operation. The TEE also has no hook for custom
  components at start-up (we re-register the handler from a custom service).
- ECDSA with an eFuse key (`MBEDTLS_HARDWARE_ECDSA_SIGN`) in the REE retries forever under
  ESP-TEE on the C5 (the Key Manager is TEE-owned); it should fail with an error instead of
  `do { … } while (!result)`.
