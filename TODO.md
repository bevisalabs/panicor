# TODO

Open points that are not security findings (those are in `TODO-SEC.md`) and not yet a plan
step in `PLAN.md`.


- **Certificates through mbedTLS's issuer path** (PLAN.md C42): the C5 exports the eFuse key's
  public key, so `epoch.c` could use `mbedtls_pk_wrap_psa` instead of replacing the signature
  of a throwaway issuer (written for the ESP32-H2). Works as it is; a simplification.
- **C5 release boards: burn the anti-DPA / constant-time eFuses before the first secure boot**
  (2026-12-03): on the C5 devkit the first Secure Boot + flash encryption boot write-protected
  ECC_FORCE_CONST_TIME, SEC_DPA_LEVEL, XTS_DPA_PSEUDO_LEVEL, XTS_DPA_CLK_ENABLE and
  SECURE_BOOT_SHA384_EN in their off state: they share WR_DIS bit 14, which ESP-IDF's app start
  sets on Secure Boot builds (`esp_security/src/init.c`, unless
  SECURE_BOOT_SKIP_WRITE_PROTECTION_SCA). The C5 has no power-glitch eFuse (the bootloader
  always enables the VDDPST glitch reset). Research 2026-12-04: PLAN.md C41; done in C41 c (`prepare` burns
  them before the first boot, docs/c5-release.md). Verify on the first board that is burnt.
- **Write-protection groups** (lesson of the ESP32-H2 devkit, 2026-11-30, and the C5 devkit):
  list every member of a group before burning it (docs/c5-release.md has the C5's groups).
- **Reset reasons are not visible to the host** (2026-12-04, parked by the user: no STATUS
  change for now): extra boots (host reboot dips, watchdog) show only as a higher boot count;
  the reason is on the UART console only (docs/hardware-tests.md, C5 warm reboots). Idea: the
  last 8 reset reasons next to `recent_boots` in STATUS, informative only (never accepts boots).
- **After DIS_DOWNLOAD_MODE an esptool connect stops the chip in the ROM until a reset**
  (2026-11-30, seen on the ESP32-H2): document for users; never run esptool against a release
  dongle.
- **Motion sensor option B** (2026-12-04, recorded, not chosen): Bosch BMI323 + BMM350 plus an
  independent second accelerometer (LIS2DW12) instead of the BNO085: finer thresholds, no
  closed fusion firmware, self-test and cross-check. Comparison and costs: `docs/sensor-options.md`.
- **Re-arm gap while tuning** (noted 2026-11-28, accepted for now): after a dry-run trigger
  the tuning screen gets no values for ~1.4 s (handshake ~400 ms, BNO085 reset ~250 ms,
  baseline 500 ms, epoch-key check ~250 ms). Host-side; an in-session re-baseline would need a
  protocol message (only in dry-run sessions).
- **One sensor-timeout after reconfirm** (2026-11-28): most likely the false USB disconnect
  fixed on 2026-11-29 (HISTORY.md); watch whether it comes back.
