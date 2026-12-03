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
| `host/` | Rust workspace: `panicord` (daemon), `panicorctl` (setup wizard and control, coordinated reboot/power-off, shutdown hook), the provisioning library (`panicor-provision`, also a developer tool, not packaged), simulator, tests; `pkg/` Debian and Arch packages, `vmtest/` VM tests |
| `firmware/` | ESP-IDF 5.5 firmware (C) |
| `hardware/` | KiCad project, generators, BOM ([hardware/README.md](hardware/README.md)) |

## Build and test

Host (Rust):
```
cd host
cargo build --release
cargo test --release
```

Firmware (ESP-IDF v6.1, targets esp32c5 and esp32h2, both with the device key in eFuse;
without `-D IDF_TARGET` the C5):
```
cd firmware
idf.py -B build-c5 -D IDF_TARGET=esp32c5 -D SDKCONFIG=build-c5/sdkconfig build
idf.py -B build-h2 -D IDF_TARGET=esp32h2 -D SDKCONFIG=build-h2/sdkconfig build
make -C components/panicor_core/test        # host-run unit tests (ASan/UBSan)
```
Variants:
```
idf.py -B build-devkit-c5 -D IDF_TARGET=esp32c5 -D SDKCONFIG=build-devkit-c5/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.defaults.swkey;sdkconfig.defaults.devkit-c5" build
                                     # devkit with the software key (devkit-h2 for the H2)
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
They install `/usr/bin/{panicord,panicorctl}`, the unit, the shutdown hook
(`/usr/lib/systemd/system-shutdown/panicor`), the Ctrl-Alt-Del redirection, the suspend hook
and the reference configuration `/etc/panicor/panicor.toml.example` (every value with its
default). Nothing is enabled. Removal (`dpkg -r` / `pacman -R`, or `panicorctl` → Maintenance)
disarms cleanly and restores systemd's Ctrl-Alt-Del; it keeps the keys in `/etc/panicor` and
the device records in `/var/lib/panicor` (`dpkg -P` removes the records, never key files).

## First use: `sudo panicorctl`

```
sudo panicorctl
```
On a machine that is not set up yet it starts the **setup wizard**: seven full-screen pages
(the twelve steps of [docs/control-concept.md](docs/control-concept.md), grouped):

```mermaid
flowchart LR
  A[1 This machine] --> B[2 Identity and dongle] --> C[3 Detection] --> D[4 Protection rules]
  D --> E[5 Hardening] --> F[6 Review and dry run] --> G[7 Protect for real]
```

A progress rail on the left, the page's questions grouped on the right: one row per value
with its recommendation for this machine (laptop, desktop or server) marked ✓, a details box
for the row under the cursor (what it does, protects against, costs). **↑↓** move, **←→** or
**Space** change a value in place, **Enter** edits a number or goes to the next page, **a**
takes every recommendation of the page, **Esc** back, **q** leaves; **x** switches Standard /
Expert. Nothing is written before page 6, which shows the whole change once (a value that
protects less than recommended needs a typed `yes`); page 7 switches from the dry run to
protection after a typed `protect`. Progress comes from the system: `sudo panicorctl` resumes
at the first open page. The Detection page's tuning shows the three phases as cards, the
thresholds as old → new with their margin, and the live chart on **g**.
`panicorctl control --lines` keeps the line dialog (small or dumb terminals, scripts).

No paths are needed: the configuration is `/etc/panicor/panicor.toml` (created with only
`dry_run = true`; every value left out has its default), the identity is in `/etc/panicor`, the
device records in `/var/lib/panicor`, the dongle is `/dev/panicor` (the udev rule the
enrolment installs; the ESP32-H2 shares VID/PID `303a:1001` with every Espressif board, so the
rule matches its serial number).

Unattended (test machines, VM tests, fleets): `sudo panicorctl setup --answers FILE`, the
wizard's steps from a TOML file (format: `host/crates/panicord/src/control/setup.rs`).

## Afterwards: `panicorctl`

```
sudo panicorctl              # the dashboard (the wizard while the setup is incomplete)
panicorctl                   # read-only overview without root
panicorctl status [--json]   # the same for scripts
sudo panicorctl control --lines   # numbered menus (small or dumb terminals)
```
Sections: Overview (what needs attention, the recommended next step), Device (enrol,
reconfirm, firmware update, USB path; Expert: prepare, signing keys, bootloader, the dongle's
counters), Configuration, Detection (live graph and tuning), Trigger, Page cache, Physical
access, Hardening, Service, Events, Maintenance (move to another machine with a kit, remove),
Reference. Every value of panicor.toml is shown with what it does, what it protects against,
what it costs, the recommendation for this machine and its default; a change that lowers the
protection needs a typed `yes`. **x** switches between Standard (the owner's decisions) and
Expert (also every timing, path and key). Every file change is shown and asked for, then
written atomically. Keys: ↑↓/jk, →/Enter into a section, Enter runs, ← back, `/` search, `r`
look again, PgUp/PgDn scroll, `q` quit.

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
