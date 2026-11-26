# panicor

A USB-A dongle that powers a Linux machine off when the machine is moved, when the dongle is
removed, or when the authenticated link to it fails. Before the power-off the dm-crypt keys
are wiped from the kernel.

```mermaid
flowchart LR
  subgraph Dongle["USB-A dongle"]
    IMU["BNO085<br/>9-axis IMU (SPI)"] --> MCU["ESP32-H2<br/>motion detection<br/>P-256 device key in eFuse"]
  end
  MCU -- "USB-Serial-JTAG, TLS 1.3<br/>X25519, mutual auth + pinning" --> D["panicord<br/>(root, Rust)"]
  D -- "motion / fault / timeout /<br/>unplug / TLS failure" --> T["wipe dm-crypt keys<br/>→ power off"]
```

> **Migration in progress** (branch `h2-ecdsa-migration`, see `PLAN.md`). The SoC moves from
> ESP32-S3 + ATECC608B to the ESP32-H2. Host tools and protocol v2 are done. The firmware in
> `firmware/` and the PCB in `hardware/` still target the ESP32-S3 until steps C4 and C6.

**Dry run is the default.** `panicord` only logs the trigger until `dry_run = false` is set
in its configuration. Test in dry run first.

## Repository

| Path | Content |
|---|---|
| [CONCEPT.md](CONCEPT.md) | design rationale and threat model |
| [PLAN.md](PLAN.md) | implementation plan and status |
| [docs/protocol.md](docs/protocol.md) | wire protocol (link frames, TLS session, provisioning) + test vectors |
| [docs/sensor-wiring.md](docs/sensor-wiring.md) | BNO085 binding (PCB and devkit) |
| [docs/hardening.md](docs/hardening.md) | Secure Boot, flash encryption, release procedure (irreversible steps) |
| `host/` | Rust workspace: `panicord` (daemon), `panicor-provision` (CA, enrolment), simulator, tests |
| `firmware/` | ESP-IDF 5.5 firmware (C) |
| `hardware/` | KiCad project, generators, BOM ([hardware/README.md](hardware/README.md)) |

## Build and test

Host (Rust):
```
cd host
cargo build --release
cargo test --release
```

Firmware (ESP-IDF v5.5, target esp32s3):
```
cd firmware
idf.py build
make -C components/panicor_core/test        # host-run unit tests (ASan/UBSan)
```

Firmware/host interop (the firmware's link, TLS and provisioning code built for the ESP-IDF
linux target, driven by the real host tools over a pty):
```
cd firmware/test/linux-device
idf.py --preview set-target linux && idf.py build
./run-interop.sh
```

## First use

1. Create the PKI (keep `ca.key` offline afterwards):
   ```
   panicor-provision init --dir /etc/panicor
   ```
2. Plug in a freshly flashed dongle and enrol it (final; the device locks provisioning):
   ```
   panicor-provision enroll --dir /etc/panicor --port /dev/ttyACM0
   ```
   A device with the eFuse ECDSA key backend that has no key yet also needs
   `--burn-ecdsa-key`: creating its key burns an eFuse block, which is irreversible.
3. Copy `host/config/panicor.example.toml` to `/etc/panicor/panicor.toml`, insert the printed
   snippet (device path, fingerprint), keep `dry_run = true`.
4. Check the system and watch the telemetry to tune thresholds:
   ```
   panicord --config /etc/panicor/panicor.toml --check
   panicord --config /etc/panicor/panicor.toml --dry-run --telemetry
   ```
5. Install the udev rule and systemd unit from `host/systemd/`, then set `dry_run = false`.
