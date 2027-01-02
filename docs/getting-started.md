# Getting started

From an empty USB port to a protected machine. What panicor is: [README](../README.md).

> [!WARNING]
> A trigger powers the machine off at once, without saving. panicor starts in **dry run**, where
> it only logs what it would have done. Do your first tests on a machine with nothing important
> on it.

## Before you start

- **A Linux machine:** x86_64, systemd, Debian 13 or newer, or Arch Linux.
- **An encrypted disk** (LUKS/dm-crypt). Without one panicor still powers the machine off, but
  the disk can simply be read afterwards.
- **A free USB-A port directly on the machine.** With a hub or an extension cable, the dongle
  could be left lying still while the machine is carried away.
- **A dongle, which you currently have to build.** You need an ESP32-C5 board and a BNO085 sensor
  board, [wired together](sensor-wiring.md#devkit-setup-esp32-c5) and loaded with the
  [panicor firmware](development.md#firmware). The [finished circuit board](../hardware/README.md)
  has not been built or tested yet.

## 1. Install

There are no ready-made packages yet; you build one.

**First the tools.** Debian:
```
sudo apt install git build-essential xz-utils curl
```
Arch Linux:
```
sudo pacman -S --needed git base-devel curl
```
You also need Rust 1.88 or newer, on both. Install it as described on
[rustup.rs](https://rustup.rs), then open a new terminal.

**Then the package.** Build it as your normal user, not as root:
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
example Ctrl-Alt-Del; see [what the package installs](usage.md#what-the-package-installs).

## 2. Set it up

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
   ([why](usage.md#development-boards)).
3. **Detection:** measures your desk at rest, harmless bumps and real movement, then suggests how
   sensitive to be.
4. **Protection rules:** what else should trigger.
5. **Hardening:** settings of your system that close gaps around panicor.
6. **Review and dry run:** shows the settings, writes them and starts the service in dry run.
7. **Protect for real:** the switch from logging to powering off. You have to type `protect`.

Stay in the dry run for a while (at least five minutes of normal use) before page 7. Type, bump
the desk, close the lid. Then run `sudo panicorctl` again: it shows how long the dry run has
lasted and what would have triggered. After an alarm in dry run the service stops; start it again
with `sudo panicorctl arm`. Once it stays quiet, finish page 7 (*Setup wizard* in the
Overview).

## 3. Everyday use

| You want to | Command |
|---|---|
| see whether you are protected | `sudo panicorctl status` |
| change settings, see past alarms | `sudo panicorctl` |
| restart the machine | `sudo panicorctl reboot` |
| switch the machine off | `sudo panicorctl poweroff` |
| **disarm,** to move the machine yourself | `sudo panicorctl disarm` |
| **arm** again | `sudo panicorctl arm` |

Once set up, panicor arms itself after every start, as soon as the dongle is there. A disarm
therefore lasts until the next reboot; `sudo panicorctl disarm --permanent` lasts until you arm it
again. Keep the machine still while it arms: movement counts as an alarm then, too.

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

[The full list](usage.md#why-it-triggered) explains every message in the log.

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

More detail: [physical attacks](physical-attacks.md) and [hardening](hardening.md).
