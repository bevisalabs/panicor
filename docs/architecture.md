# Architecture

The parts of panicor and how they fit together. The reasons behind the design are in
[CONCEPT.md](../CONCEPT.md), the wire format in [protocol.md](protocol.md).

```mermaid
flowchart LR
  subgraph Dongle["USB-A dongle"]
    IMU["BNO085<br/>9-axis IMU (SPI)"] --> MCU["ESP32-C5<br/>motion detection<br/>P-256 device key in eFuse"]
  end
  MCU -- "USB-Serial-JTAG, TLS 1.3<br/>X25519, mutual auth + pinning" --> D["panicord<br/>(root, Rust)"]
  D -- "motion / fault / timeout /<br/>unplug / TLS failure" --> T["wipe dm-crypt keys<br/>→ power off"]
```

- **The dongle** reads the sensor and compares it with the thresholds the host sent when arming.
  It holds no policy: it reports, the host decides.
- **`panicord`** runs as root. It arms when it starts, disarms on a clean stop, and treats
  everything it cannot verify as a trigger.
- **The link** is a serial byte stream over USB with TLS 1.3 inside. Each side pins the other's
  identity at enrolment. What each mechanism defends against:
  [hardening.md](hardening.md#what-protects-what).
- **The trigger** wipes the dm-crypt keys and powers off under a fixed deadline. Order, timing
  and measurements: [hardening.md](hardening.md#host-side).

## State of the hardware

The only supported chip is the ESP32-C5. Firmware and host tools run on ESP32-C5 development boards
with a BNO085 breakout ([results](hardware-tests.md)). The PCB for the ESP32-C5 is routed and
passes its design checks, but no person has reviewed it and it has not been built
([hardware/README.md](../hardware/README.md#status)). The earlier ESP32-H2 design and devkit are
history (`PLAN.md` C42).

## Repository

| Path | Content |
|---|---|
| `host/` | Rust workspace, see below |
| `host/config/` | reference configuration |
| `host/systemd/` | service, shutdown and sleep hooks, drop-ins, udev rule template |
| `host/pkg/` | Debian and Arch packages (`stage.sh` is the installed file tree) |
| `host/vmtest/` | end-to-end tests and experiments in virtual machines |
| `host/hwtest/` | tools for power-off tests on real machines |
| `firmware/` | ESP-IDF firmware (C) for the ESP32-C5 |
| `firmware/test/linux-device/` | the firmware's link, TLS and provisioning code as a Linux process |
| `firmware/tools/` | `secure.sh` for Secure Boot builds, helper scripts |
| `hardware/` | KiCad project, its generators, parts list |
| `docs/` | documentation ([index](README.md)) and protocol test vectors |

### Host crates (`host/crates/`)

| Crate | Content |
|---|---|
| `panicord` | the daemon: arming, monitoring, key wipe, power-off |
| `panicorctl` | setup wizard and control, coordinated reboot and power-off, shutdown hook |
| `panicor-provision` | enrolment, updates and dongle preparation. `panicorctl` uses it as a library; its own binary is a developer tool and not packaged |
| `panicor-link` | serial port, sessions, TLS, device records |
| `panicor-proto` | message encoding and decoding |
| `panicor-pki` | certificates |
| `panicor-sim` | simulated dongle for the tests |

### Firmware components (`firmware/`)

| Path | Content |
|---|---|
| `main/` | application: sessions, sensor task, key store, updates, tamper check; pin map in `board.h` |
| `components/panicor_core/` | portable protocol and detection code, with unit tests that run on the host |
| `components/bno08x/` | sensor driver |
| `components/panicor_tee/` | services running in the chip's trusted execution environment ([notes](ESP32-C5-TEE-KB.md)) |
