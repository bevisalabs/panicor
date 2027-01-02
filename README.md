<p align="center">
  <img src="docs/images/banner.png" alt="panicor: a USB dongle that cuts the power of your Linux machine when someone takes it" width="100%">
</p>

<p align="center">
  <a href="https://github.com/bevisalabs/panicor/actions/workflows/host-tests.yml"><img src="https://github.com/bevisalabs/panicor/actions/workflows/host-tests.yml/badge.svg" alt="Host tests"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License: AGPL-3.0"></a>
  <img src="https://img.shields.io/badge/platform-Linux-lightgrey" alt="Platform: Linux">
  <img src="https://img.shields.io/badge/status-in%20development-orange" alt="Status: in development">
</p>

<p align="center">
  <a href="docs/getting-started.md"><b>Get started</b></a> ·
  <a href="docs/usage.md">Using it</a> ·
  <a href="hardware/README.md">Hardware</a> ·
  <a href="docs/README.md">All documents</a>
</p>

Your disk is encrypted. But as long as the machine is running, the key is in its memory, and
whoever carries the machine away carries the key with it.

**panicor closes that gap.** Plug in a small dongle, and your computer notices when it is picked
up. Before the thief is out of the door, the disk keys are gone and the power is off.

## What happens when someone grabs it

| 🫳 | 🔑 | ⚡ | 🔒 |
|:---:|:---:|:---:|:---:|
| **Someone lifts the machine** or pulls out the dongle. | **The disk keys are wiped** from memory. | **The power goes off,** usually in less than a second. | **What is left:** a computer that is off, with a locked disk. |

And you? Switch it on, enter your passphrase, carry on.

## Why you might like it

- 🏠 **Made for machines that stay on:** the home server, the workstation in a shared office, the
  laptop on the desk.
- 🤝 **Dongle and computer know each other.** They are paired once. Swapping the dongle or cutting
  the connection sets off the alarm.
- 🎚️ **Tuned to your desk.** The setup measures what is normal where the machine stands, so that
  typing and the odd bump are fine.
- 🧪 **Try it without risk.** It starts in dry run and only tells you what it *would* have done.
- 🧭 **One program for everything.** `panicorctl` guides you through the setup and explains every
  choice.
- 🔓 **Open from end to end:** software, firmware and circuit board.

## The dongle

<p align="center">
  <img src="docs/images/pcb.png" alt="The circuit board from both sides. Top: processor module and USB plug. Bottom: motion sensor and power supply." width="100%">
</p>

Hardly bigger than a USB stick: the board measures 29.5 × 16 mm, with a motion sensor on one side
and the processor on the other. This is a computer rendering. The board is designed but
[has not been built yet](hardware/README.md); until then, panicor runs on a
[development board you wire up yourself](docs/sensor-wiring.md#devkit-setup-esp32-c5).

## Try it

You need a Linux machine (Debian 13 or newer, or Arch) with an encrypted disk, and a dongle. Build
and install the package as described in the [guide](docs/getting-started.md), plug the dongle in
and run:

```
sudo panicorctl
```

The setup takes you by the hand from there.

> [!WARNING]
> An alarm cuts the power **without saving**. Stay in dry run until you trust your settings, and
> try it first on a machine with nothing important on it. panicor is still in development.

## Good to know

panicor notices **movement**. It does not help if someone pulls the power plug without moving the
machine, or if your disk unlocks itself at every start. What it can and cannot do, without the
marketing: [the limits](docs/getting-started.md#what-panicor-cannot-do).

## Find your way

| I want to … | |
|---|---|
| install panicor and set it up | [Getting started](docs/getting-started.md) |
| look up a setting, a command or the reason of an alarm | [Using panicor](docs/usage.md) |
| build the dongle | [Hardware](hardware/README.md) · [Wiring a development board](docs/sensor-wiring.md) |
| know how secure it is | [Hardening](docs/hardening.md) · [Physical attacks](docs/physical-attacks.md) |
| understand it or work on it | [Architecture](docs/architecture.md) · [Development](docs/development.md) |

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
