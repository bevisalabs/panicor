# TODO

Open points that are not security findings (those are in `TODO-SEC.md`) and not yet a plan
step in `PLAN.md`.

- **`panicorctl status` reports "Host identity missing" with `--config`** (2026-11-30, low priority):
  it checks `/etc/panicor` instead of the host certificate and key paths in the given
  panicor.toml; the daemon itself uses the configured paths. Seen with `~/.panicor/panicor.toml`.
- **On the ESP32-C5: replace option B** (PLAN.md C32): read the eFuse key's public key with
  `psa_export_public_key` (`SOC_ECDSA_SUPPORT_EXPORT_PUBKEY`) and drop `ks_adopt_public_key`,
  PROV SET_PUBKEY and status 6; certificates can then use mbedTLS's issuer path directly
  (`mbedtls_pk_wrap_psa` works when the public key is exportable).
- **Release lockdown on the C5: decide the power-glitch detector first** (2026-11-30): on the H2,
  write-protecting DIS_ICACHE (as ESP-IDF's release switch does) froze its whole WR_DIS group,
  POWERGLITCH_EN included. List every member of a write-protection group before burning it;
  `panicor-provision prepare` / the release flow should burn the wanted glitch settings before.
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
