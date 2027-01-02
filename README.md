# panicor

panicor switches a Linux machine off when somebody moves it or carries it away.

A small USB dongle with a motion sensor sits in the machine. A background service watches the
dongle. When the machine is moved, the dongle is pulled out, or the dongle stops answering, the
service removes the disk encryption keys from memory and cuts the power. Whoever takes the
machine gets one that is switched off, with its disk locked.

It is meant for people who leave a running Linux machine with an encrypted disk (LUKS) somewhere
it could be taken: a home server, a workstation, a laptop on a desk.

> [!WARNING]
> - **A trigger powers the machine off at once, without saving.** Unsaved work is lost, as if the
>   plug had been pulled. The data on the disk stays and opens with your passphrase as usual.
> - **Start with the dry run** (the default): panicor then only logs what it would have done. Do
>   your first tests on a machine with nothing important on it.
> - **panicor is under development.** It runs on a development board; the finished dongle has
>   been designed but not built yet. Configuration and protocol can change without notice.

## How it works

```mermaid
flowchart LR
  D["Dongle<br/>motion sensor"] -- "encrypted USB link:<br/>all quiet, many times a second" --> S["panicord<br/>service on your machine"]
  S -- "movement, silence,<br/>dongle removed or replaced" --> W["Wipe the disk keys<br/>from memory"] --> O["Power off"]
```

The dongle and your machine are paired once, and each then accepts only the other. While
panicor is **armed**, anything other than a steady "all quiet" from your own dongle counts as an
alarm. Cutting the connection or plugging in a different dongle therefore does not help a thief.

## What you need

- **A Linux machine:** x86_64, systemd, Debian 13 or newer, or Arch Linux.
- **An encrypted disk** (LUKS/dm-crypt). Without one panicor still powers the machine off, but
  the disk can simply be read afterwards.
- **A free USB-A port directly on the machine.** With a hub or an extension cable, the dongle
  could be left lying still while the machine is carried away.
- **A dongle, which you currently have to build.** You need an ESP32-C5 board and a BNO085 sensor
  board, [wired together](docs/sensor-wiring.md#devkit-setup-esp32-c5) and loaded with the
  [panicor firmware](docs/development.md#firmware). The [finished circuit board](hardware/README.md)
  has not been built or tested yet.

## Install

There are no ready-made packages yet; you build one. This needs git, a C compiler and
[Rust](https://rustup.rs) 1.88 or newer.

```
git clone https://github.com/bevisalabs/panicor.git
cd panicor
```

Debian:
```
host/pkg/build-deb.sh
sudo dpkg -i host/dist/panicor_*.deb
```

Arch Linux:
```
host/pkg/build-arch.sh
sudo pacman -U host/dist/panicor-*.pkg.tar.zst
```

The service is not started by the installation. A few system settings do change right away, for
example Ctrl-Alt-Del; see [what the package installs](docs/usage.md#what-the-package-installs).

## First setup

Put the machine where it will stay, plug the dongle in and run:

```
sudo panicorctl
```

A setup wizard leads you through seven pages. It recommends a value for every choice, and you can
leave with **q** and continue later.

1. **This machine:** what it offers, and whether it is a laptop, a desktop or a server.
2. **Identity and dongle:** pairs the two. Do this in a place you trust. Pairing is final for the
   dongle, and the wizard tells you before it does anything to the chip that cannot be undone.
   With a self-built development dongle, answer **n** to "Project CA on this host?"
   ([why](docs/usage.md#development-boards)).
3. **Detection:** measures your desk at rest, harmless bumps and real movement, then suggests how
   sensitive to be.
4. **Protection rules:** what else should trigger.
5. **Hardening:** settings of your system that close gaps around panicor.
6. **Review and dry run:** shows the settings, writes them and starts the service in dry run.
7. **Protect for real:** the switch from logging to powering off. You have to type `protect`.

Stay in the dry run for a while (at least five minutes of normal use) before page 7. Type, bump
the desk, close the lid. Then run `sudo panicorctl` again: it shows how long the dry run has
lasted and what would have triggered. After an alarm in dry run the service stops; start it again
with `sudo systemctl start panicord`. Once it stays quiet, finish page 7 (*Setup wizard* in the
Overview).

## Everyday use

| You want to | Command |
|---|---|
| see whether you are protected | `panicorctl status` |
| change settings, see past alarms | `sudo panicorctl` |
| restart the machine | `sudo panicorctl reboot` |
| switch the machine off | `sudo panicorctl poweroff` |
| move the machine yourself: disarm first | `sudo systemctl stop panicord` |
| arm again | `sudo systemctl start panicord` |

Once set up, panicor arms itself after every start, as soon as the dongle is there.

**While armed, restart and switch off only with `panicorctl`.** It closes all programs properly
and wipes the keys at the end. The desktop's restart button and a plain `systemctl reboot` are
refused.

These trigger while armed:

- moving, lifting or tilting the machine;
- pulling the dongle out, or any break in its connection;
- **pressing the power button or Ctrl-Alt-Del**;
- forcing the machine to sleep. Normal sleep is blocked, also when you close the lid, but the
  lid's magnets can trigger the sensor;
- killing the service;
- optionally, plugging in any new USB device.

[The full list](docs/usage.md#why-it-triggered) explains every message in the log.

## When something goes wrong

- **The machine switched itself off.** Switch it on and unlock the disk as usual.
  `journalctl -u panicord` names the reason of the last trigger (on machines with UEFI).
- **It triggers too easily.** Disarm, then run `sudo panicorctl` and repeat the measurement under
  *Detection*. Switch back to the dry run under *Service* until it is quiet.
- **It switches off at every start.** In the boot menu, add this to the kernel command line for
  one start, then fix the cause with `sudo panicorctl`:
  ```
  systemd.mask=panicord.service
  ```
- **The dongle is refused** because it was used elsewhere. Check that nobody tampered with it,
  then choose *Device → Accept the dongle's current state (reconfirm)* in `sudo panicorctl`.
- **The dongle is lost or broken.** The machine still starts, but it is **not protected**. Only
  with the optional "red mode" does a missing dongle trigger; use the boot menu entry above then.
- **You want to remove panicor.** Use *Maintenance → Remove panicor* in `sudo panicorctl`. Your
  keys in `/etc/panicor` are kept.

## What panicor cannot do

- **It cannot react to a sudden loss of power.** If somebody pulls the plug, or holds the power
  button on a machine where panicor cannot see the press, the keys stay in memory for a short time
  and could be read with special equipment. Memory encryption in the processor helps against this.
- **It only notices movement.** Opening the case without moving the machine goes unseen.
- **It does not help if the disk unlocks itself.** If your machine starts without a passphrase or
  PIN, a thief can simply switch it on again.
- **Contents of recently used files can remain in memory** after the power-off. The setup offers a
  system setting (`init_on_free`) that reduces this.
- **It does not protect against somebody who is already root** on the machine, or against
  laboratory attacks on the dongle's chip.
- **Development dongles are easier to attack** than the planned sealed one: they have no real
  tamper protection, and their chip is usually not locked.

More detail: [physical attacks](docs/physical-attacks.md) and [hardening](docs/hardening.md).

## Documentation

- [Using panicor](docs/usage.md): the wizard, `panicorctl`, unattended setup, all trigger reasons
- [Hardening](docs/hardening.md): what protects what, and locking a dongle down for good
- [Architecture](docs/architecture.md): the parts and how they trust each other
- [Development](docs/development.md): building, testing, firmware
- [All documents](docs/README.md), sorted by reader

The installed package contains only this page, *Using panicor* and *Hardening*. Everything else is
in the [repository](https://github.com/bevisalabs/panicor).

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
