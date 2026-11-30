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

> **Not yet tested on hardware.** Firmware (ESP32-H2, fallback ESP32-C6), host tools and the
> PCB (ESP32-H2-MINI-1, unrouted) are built and checked in software only; the device steps
> are listed in `PLAN.md` (C0, C8).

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
| `host/` | Rust workspace: `panicord` (daemon), `panicorctl` (coordinated reboot/power-off, shutdown hook), `panicor-provision` (CA, enrolment), simulator, tests; `pkg/` Debian and Arch packages, `vmtest/` VM tests |
| `firmware/` | ESP-IDF 5.5 firmware (C) |
| `hardware/` | KiCad project, generators, BOM ([hardware/README.md](hardware/README.md)) |

## Build and test

Host (Rust):
```
cd host
cargo build --release
cargo test --release
```

Firmware (ESP-IDF v5.5, target esp32h2; device key in eFuse):
```
cd firmware
idf.py build
make -C components/panicor_core/test        # host-run unit tests (ASan/UBSan)
```
Variants:
```
idf.py -B build-swkey -D SDKCONFIG=build-swkey/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.defaults.swkey" build   # H2, software key
idf.py -B build-c6 -D SDKCONFIG=build-c6/sdkconfig -D IDF_TARGET=esp32c6 build      # ESP32-C6 fallback
```

Firmware/host interop (the firmware's link, TLS and provisioning code built for the ESP-IDF
linux target, driven by the real host tools over a pty):
```
cd firmware/test/linux-device
idf.py --preview set-target linux && idf.py build
./run-interop.sh
```

## Install

Packages for Debian 13+ and Arch Linux (built from the release binaries):
```
cd host && ./dist.sh          # dist/panicor_VERSION-1_amd64.deb, dist/panicor-VERSION-1-x86_64.pkg.tar.zst
sudo dpkg -i panicor_*.deb                       # Debian
sudo pacman -U panicor-*.pkg.tar.zst             # Arch
```
They install `/usr/bin/{panicord,panicorctl,panicor-provision}`, the unit, the shutdown hook
(`/usr/lib/systemd/system-shutdown/panicor`), the Ctrl-Alt-Del redirection and the
configuration template `/etc/panicor/panicor.toml.example`. Nothing is enabled. Removal
(`dpkg -r` / `pacman -R`) disarms cleanly and restores systemd's Ctrl-Alt-Del; it keeps the
keys in `/etc/panicor` and the device records in `/var/lib/panicor` (`dpkg -P` removes the
records, never key files).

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
3. Copy `/etc/panicor/panicor.toml.example` to `/etc/panicor/panicor.toml`, insert the printed
   snippet (device path, fingerprint), keep `dry_run = true`.
4. Check the system and watch the telemetry to tune thresholds:
   ```
   panicord --config /etc/panicor/panicor.toml --check
   panicord --config /etc/panicor/panicor.toml --dry-run --telemetry
   ```
   or tune interactively (live graph, calibration with rest / allowed disturbances / must
   trigger, threshold proposals; dry run, stops a running panicord first):
   ```
   panicorctl control        # section Detection → Tune thresholds
   panicorctl tune --config /etc/panicor/panicor.toml
   ```
5. Install the udev rule (the one `enroll` printed: the ESP32-H2 shares VID/PID `303a:1001`
   with every Espressif dev board, so the rule matches the device's serial number), use
   `device = "/dev/panicor"`, set `dry_run = false`, then `systemctl enable --now panicord`.

## Overview and configuration: `panicorctl status` / `panicorctl control`

```
panicorctl status            # what this machine is configured for (read-only, also as a user)
panicorctl status --json     # the same for scripts
sudo panicorctl control      # overview and adopting the configuration
sudo panicorctl control --lines   # numbered menus (small or dumb terminals, scripts)
```
`control` shows, per section (Device, Configuration, Trigger, Page cache, Hardening, Service,
Reference), what is in place, what is open and the recommended next step, and runs the step
you pick: host identity and enrolment (the eFuse burn only after typing `burn`), every value of
panicor.toml (timings, thresholds, trigger, watchdog; validated with panicord's own parser),
`init_on_free=1` on the kernel command line, `kernel.sysrq = 16`, the page-cache calibration,
starting and stopping panicord. Every file change is shown as it is and as it will read, asked
for, and written atomically. Keys: ↑↓/jk, →/Enter into a section, Enter runs, ← back, `/`
search, `r` look again, PgUp/PgDn scroll, `q` quit.

## Reboot and power-off while armed

```
sudo panicorctl reboot
sudo panicorctl poweroff
```
systemd stops every service in order (Docker and the like included), unmounts the filesystems,
and the shutdown hook wipes the disk keys at the very end; panicord stays armed until it is
stopped last, so moving the machine meanwhile still triggers. While armed, a plain
`systemctl reboot` or the desktop's Restart is refused (logind inhibitor); the coordinated
power-off is `panicorctl poweroff` / `reboot` (root, e.g. over SSH). **The power button and
Ctrl-Alt-Del trigger** (key wipe and power-off within milliseconds): both are physical access,
and on laptops a tap and a hold of the power button look the same to the system, while a hold
ends in the machine's own power cut after about 4 s with the keys in RAM. Suspend is blocked while armed
(also the lid), and a suspend that starts anyway triggers. A shutdown that bypasses all of that triggers too. Details: [docs/hardening.md](docs/hardening.md).

## License

Copyright (C) 2026 The panicor authors.

- **Software and documentation** (host tools, firmware, docs): free software under the GNU
  Affero General Public License, version 3 or (at your option) any later version. It is
  distributed WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
  FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE).
- **Hardware design** (`hardware/`: schematic, PCB, generators, fabrication outputs): CERN Open
  Hardware Licence Version 2, Strongly Reciprocal (CERN-OHL-S-2.0). See
  [hardware/LICENSE](hardware/LICENSE).
- **Third-party code keeps its own license:** the Rust crates and the ESP-IDF components this
  project depends on (MIT, Apache-2.0, ISC, BSD-3-Clause, Unicode-3.0), and the KiCad
  footprints in `hardware/lib/panicor.pretty/` (CC-BY-SA 4.0 with the KiCad library exception,
  [hardware/lib/LICENSE.md](hardware/lib/LICENSE.md)).
