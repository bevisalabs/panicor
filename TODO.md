# TODO

Open points that are not security findings (those are in `TODO-SEC.md`) and not yet a plan
step in `PLAN.md`.


- **Option B only for the H2** (PLAN.md C32, C40): the C5 exports the eFuse key's public key
  (done 2026-12-03, `keystore_ecdsa.c`). PROV SET_PUBKEY / status 6 and `--ik-public` stay for
  the H2 boards; certificates could use mbedTLS's issuer path directly on the C5
  (`mbedtls_pk_wrap_psa`).
- **C5 release boards: burn the anti-DPA / constant-time eFuses before the first secure boot**
  (2026-12-03): on the C5 devkit the first Secure Boot + flash encryption boot write-protected
  ECC_FORCE_CONST_TIME, SEC_DPA_LEVEL, XTS_DPA_PSEUDO_LEVEL, XTS_DPA_CLK_ENABLE and
  SECURE_BOOT_SHA384_EN in their off state: they share WR_DIS bit 14, which ESP-IDF's app start
  sets on Secure Boot builds (`esp_security/src/init.c`, unless
  SECURE_BOOT_SKIP_WRITE_PROTECTION_SCA). The C5 has no power-glitch eFuse (the bootloader
  always enables the VDDPST glitch reset). Research 2026-12-04: PLAN.md C41. `panicor-provision prepare` and panicorctl's release flow know only the
  H2 so far (chip check, bootloader at 0x0; the C5 bootloader is at 0x2000).
- **Release lockdown on the C5: decide the power-glitch detector first** (2026-11-30): on the H2,
  write-protecting DIS_ICACHE (as ESP-IDF's release switch does) froze its whole WR_DIS group,
  POWERGLITCH_EN included. List every member of a write-protection group before burning it;
  `panicor-provision prepare` / the release flow should burn the wanted glitch settings before.
- **Reset reasons are not visible to the host** (2026-12-04, parked by the user: no STATUS
  change for now): extra boots (host reboot dips, watchdog) show only as a higher boot count;
  the reason is on the UART console only (docs/hardware-tests.md, C5 warm reboots). Idea: the
  last 8 reset reasons next to `recent_boots` in STATUS, informative only (never accepts boots).
- **After DIS_DOWNLOAD_MODE an esptool connect stops the chip in the ROM until a reset**
  (2026-11-30, H2): document for users; never run esptool against a release dongle.
- **ESP32-C5 will most probably replace the H2** (noted 2026-11-29, user): it has features we
  want; ESP-IDF 5.5.6 `soc_caps.h` already shows a recovery bootloader in ROM
  (`SOC_RECOVERY_BOOTLOADER_SUPPORTED`: a failed bootloader update no longer bricks it) and
  bootloader anti-rollback (`SOC_BOOTLOADER_ANTI_ROLLBACK_SUPPORTED`); it is also in the list of
  chips with the ECDSA peripheral. To check on ESP-IDF 6.1 before the move: ECDSA with eFuse keys
  (P-256), USB-Serial-JTAG, Secure Boot schemes, flash encryption, eFuse layout (key blocks,
  SECURE_VERSION width), current draw, module size. Comes after the ESP-IDF 6.x port (PLAN.md C32).
- **ESP32-C6 instead of the H2: is there a benefit?** (noted 2026-11-28, later) Compare on the
  devkits: TLS handshake and arming time (H2: 1.4 s, of which ~400 ms TLS), telemetry CPU
  headroom at 100 Hz, current draw, key storage (the C6 has no ECDSA peripheral: software key
  or DS/RSA only, so no eFuse-bound P-256 identity), USB-Serial-JTAG behaviour, price and
  module size for the PCB. Firmware already builds for the C6 (`board.h` C6 block, VERIFY pins).
- **Re-arm gap while tuning** (noted 2026-11-28, accepted for now): after a dry-run trigger
  the tuning screen gets no values for ~1.4 s (handshake ~400 ms, BNO085 reset ~250 ms,
  baseline 500 ms, epoch-key check ~250 ms). Host-side; an in-session re-baseline would need a
  protocol message (only in dry-run sessions).
- **One sensor-timeout after reconfirm** (2026-11-28): most likely the false USB disconnect
  fixed on 2026-11-29 (HISTORY.md); watch whether it comes back.
