# PLAN

## Goal

Implement the complete panicor solution described in `CONCEPT.md`:

- an orderable PCB (KiCad project plus fabrication outputs) for the USB-A dongle,
- a concrete bill of materials (ESP32-S3-WROOM-1, BNO085, ATECC608B, power, USB, ESD),
- ESP-IDF firmware (C, no Arduino),
- the Rust host daemon and provisioning tool,
- documentation of how the BNO085 is wired and configured (interface, pins, reports).

## Architecture

```mermaid
flowchart LR
  subgraph Dongle["USB-A dongle"]
    IMU["BNO085<br/>(SPI)"] --> MCU["ESP32-S3-WROOM-1<br/>Secure Boot, flash enc."]
    SE["ATECC608B<br/>(I2C, device key)"] --- MCU
  end
  MCU -- "USB CDC<br/>TLS 1.3, mutual auth" --> D["panicord (Rust)<br/>root, mlockall"]
  D -- "threshold / timeout /<br/>auth failure" --> T["trigger:<br/>dm-crypt key wipe<br/>→ reboot(POWER_OFF)"]
  P["panicor-provision"] -. "CA, certs, pinning" .-> MCU
  P -. "config" .-> D
```

## Steps

### Repository and tooling
- [x] 1. `git init`, `.gitignore` (keys, certs, local config, build outputs), `README.md`.
- [x] 2. Toolchains: rustup (user-level), ESP-IDF v5.x in `~/esp` (user-level), KiCad 9
      (`pacman`, needs the user's sudo).

### Shared protocol
- [x] 3. `docs/protocol.md`: frame format, message types, config exchange, timeouts.
- [x] 4. Rust crate `panicor-proto`: frame encode/decode with strict validation, unit tests.
      Matching C module in the firmware, shared test vectors so both sides are checked
      against the same bytes.

### Host software (Rust workspace in `host/`)
- [x] 5. Transport: serial (CDC-ACM) device opened raw, `Read + Write` adapter.
- [x] 6. TLS client with rustls, CA and device-fingerprint pinning, client cert.
- [x] 7. State machine `ARMING → ARMED → TRIGGERED`, heartbeat timeout, sequence check,
      config push and acknowledgement.
- [x] 8. Trigger action: pre-opened handles, dm-crypt key wipe stage, watchdog thread,
      `reboot(LINUX_REBOOT_CMD_POWER_OFF)` with sysrq fallback; dry-run is the default.
- [x] 9. Startup checks and warnings: memory encryption, `init_on_free`, suspend; optional
      logind inhibitor (`inhibit_suspend`).
- [x] 10. Config file (TOML) with a committed template and a gitignored local file; systemd
      unit.
- [x] 11. `panicor-provision`: create CA and host cert, provision the device over USB, write
      pinned fingerprints.
- [x] 12. Device simulator (software key, pseudo-terminal) for integration tests: handshake,
      timeout, sequence gap, replay, wrong device, threshold trigger — all in dry-run.

### Firmware (ESP-IDF project in `firmware/`)
- [x] 13. Board header with all pin assignments (shared between devkit wiring and PCB).
- [x] 14. BNO085 driver over SPI (SHTP protocol): reset, product ID, enable rotation vector,
      calibrated gyro and linear acceleration reports, interrupt-driven reads.
- [x] 15. Detection: baseline on arming, thresholds and debounce from `CONFIG`.
- [x] 16. USB CDC with TinyUSB, mbedTLS server over custom BIO.
- [x] 17. Key-store interface with backends: software (dev), ATECC608B (`esp-cryptoauthlib`).
      The DS peripheral was dropped: on the ESP32-S3 it supports RSA only, the protocol uses
      ECDSA P-256.
- [x] 18. Provisioning commands (only while unlocked): generate key, return public key/CSR,
      store device cert and pinned host fingerprint.
- [x] 19. Release configuration for Secure Boot v2, flash encryption and interface lockdown,
      documented in `docs/hardening.md`. Not executed; eFuse steps only with explicit
      confirmation.

### Hardware (KiCad project in `hardware/`)
- [x] 20. Part selection with exact part numbers, verified against datasheets, in
      `hardware/BOM.md` (with supplier part numbers).
- [x] 21. Schematic: USB-A plug, ESD, LDO, ESP32-S3-WROOM-1(U), BNO085 in SPI mode,
      ATECC608B, status LED, boot/reset/strapping test pads, tamper input pads.
- [ ] 22. Layout: USB-stick outline, 2-layer (4-layer if needed for the BNO085), ERC/DRC
      clean with `kicad-cli`. Done: generated placement, outline, GND pours, antenna keep-out,
      DRC 0 violations, schematic parity 0 issues. **Open: routing** (Freerouting via
      `hardware/gen/route.sh` needs the user's go-ahead, or interactive routing in KiCad).
- [ ] 23. Fabrication outputs: Gerbers, drill, BOM, pick-and-place, assembly drawing, in the
      format of the chosen manufacturer. Done: `hardware/gen/fab.sh` (JLCPCB settings); it
      only zips Gerbers once DRC is clean, i.e. after routing.
- [x] 24. `docs/sensor-wiring.md`: how the BNO085 is bound (SPI mode strapping via PS0/PS1,
      pins, interrupt, reset, wake, crystal, decoupling, mounting orientation and axis
      mapping) — also for the devkit + breakout setup.

### Testing
- [x] 25. `cargo test` for protocol, state machine, trigger sequencing (with a mocked
      power-off), and the simulator-based integration tests.
- [x] 26. Firmware: host-run unit tests for frame codec and detection logic (shared test
      vectors) in `firmware/components/panicor_core/test`. Interop test: the firmware's link,
      session and provisioning code built for the ESP-IDF linux target
      (`firmware/test/linux-device`) against the real `panicor-provision` and `panicord`.
      On-target smoke test with the devkit: pending hardware.
- [ ] 27. End-to-end test procedure with real hardware in dry-run, documented.

## Open questions

Answered (2026-11-15):

- Toolchains: rustup and ESP-IDF installed user-level by Claude; KiCad installed by the user
  (`sudo pacman -S kicad`).
- PCB: JLCPCB, bare board plus stencil; the user hand-assembles everything, including the
  BNO085 with hot air or a hotplate. Design for JLC 2-layer/4-layer standard capabilities.
- Testing: simulator-based integration tests and host-run firmware unit tests as in steps
  25–27.
- Host language: Rust confirmed.
