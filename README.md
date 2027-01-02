<p align="center">
  <img src="docs/images/hero.png" width="100%" alt="panicor. Touch the computer, and it turns itself off. A small USB dongle above a gold line that runs flat, jolts and ends.">
</p>

Your disk is encrypted, but while the computer runs, its key sits in memory. Anyone who carries the
running machine away carries the key along.

panicor is a small USB dongle and a Linux service that prevent this. The dongle feels when the
machine is moved. The service then wipes the disk keys and cuts the power. What the thief has left
is a computer that is off, with a locked disk.

**[Get started](docs/getting-started.md)** &nbsp;&nbsp; [Everyday use](docs/getting-started.md#3-everyday-use) &nbsp;&nbsp; [What it cannot do](docs/getting-started.md#what-panicor-cannot-do) &nbsp;&nbsp; [All documents](docs/README.md)

## What happens when someone touches it

<p align="center">
  <img src="docs/images/timeline.png" width="100%" alt="Timeline after the alarm. 0 ms: the dongle reports the movement. 2 ms: the disk keys are wiped. 29 ms: cached files are cleared. 32 ms: the power is told to go off. 116 ms: the disk has stopped.">
</p>

Measured on a laptop, drawn to scale. Pulling the dongle out has the same effect. Afterwards you
switch the machine on, enter your passphrase and carry on.

## Is it for you?

| A good match | Not what you need |
|---|---|
| A home server, a workstation or a laptop that stays on in one place | A laptop you carry around while it runs |
| Linux with an encrypted disk (Debian 13 or newer, or Arch) | A disk that unlocks itself at every start |
| You worry about someone taking the machine | You worry about someone who is already root on it |

## Try it

> [!WARNING]
> An alarm cuts the power **without saving**. panicor therefore starts in dry run, where it only
> writes down what it would have done. Stay there until you trust your settings. panicor is still
> in development.

1. **Get a dongle.** For now you [wire one up yourself](docs/sensor-wiring.md#devkit-setup-esp32-c5)
   from two small boards.
2. **Build and install the package.** The [guide](docs/getting-started.md#1-install) has every
   command for Debian and Arch.
3. **Plug the dongle in and start the setup.** It measures what is normal on your desk and explains
   every choice:

   ```
   sudo panicorctl
   ```

## Living with it

Once it is set up, panicor arms itself after every start. You need to remember two commands:

| Before you move the computer | When it is back in its place |
|---|---|
| `sudo panicorctl disarm` | `sudo panicorctl arm` |

Restart and switch off with `sudo panicorctl reboot` and `sudo panicorctl poweroff`.
[More on everyday use](docs/getting-started.md#3-everyday-use)

## The dongle

<p align="center">
  <img src="docs/images/board.png" width="100%" alt="The circuit board from both sides. Top: the processor, which keeps the secret key, and the USB plug. Bottom: the motion sensor and a socket for a case switch.">
</p>

About the size of a USB stick: 29.5 × 16 mm plus the plug. It is paired with one computer, and
neither accepts a stranger in place of the other. This is a rendering:
[the board](hardware/README.md) is designed, but not built yet.

## Find out more

| You want to | Read |
|---|---|
| **use it** | [Getting started](docs/getting-started.md), [all commands and messages](docs/usage.md) |
| **check it** | [How secure it is](docs/hardening.md), [physical attacks](docs/physical-attacks.md), [security history](HISTORY.md) |
| **build it** | [The circuit board](hardware/README.md), [wiring a development board](docs/sensor-wiring.md) |
| **change it** | [How it works inside](docs/architecture.md), [development](docs/development.md) |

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
