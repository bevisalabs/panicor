# TODO

Open points that are not security findings (those are in `TODO-SEC.md`) and not yet a plan
step in `PLAN.md`.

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
