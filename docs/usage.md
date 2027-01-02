# Using panicor

Reference for the installed package. For the first steps see [Getting started](getting-started.md).

## What the package installs

| Path | Purpose |
|---|---|
| `/usr/bin/panicord`, `/usr/bin/panicorctl` | the daemon, and the program to set it up and control it |
| `/usr/lib/systemd/system/panicord.service` | the service; **not enabled** by the installation |
| `/usr/lib/systemd/system-shutdown/panicor` | shutdown hook: wipes the disk keys at the end of every shutdown |
| `/usr/lib/systemd/system-sleep/panicor` | suspend hook: a suspend while armed triggers |
| `/etc/systemd/system/ctrl-alt-del.target`, `panicor-ctrl-alt-del.service` | Ctrl-Alt-Del goes through `panicorctl`: trigger while armed, otherwise reboot |
| `/usr/lib/systemd/system.conf.d/panicor.conf` | pressing Ctrl-Alt-Del seven times no longer forces a reboot |
| `/usr/lib/systemd/logind.conf.d/50-panicor.conf` | closing the lid respects the suspend block |
| `/usr/lib/sysctl.d/50-panicor.conf` | `kernel.sysrq = 16`: the keyboard's SysRq keys can only sync |
| `/etc/panicor/panicor.toml.example` | reference configuration, every value explained |
| `/usr/share/panicor/99-panicor.rules.example` | template of the udev rule |
| `/usr/share/doc/panicor/` | documentation |

The hooks and system settings work without the service being enabled. The package contains no dongle
firmware.

**Removing it** (`dpkg -r panicor`, `pacman -R panicor`, or `panicorctl` → Maintenance) disarms
cleanly and gives Ctrl-Alt-Del back to systemd. The keys in `/etc/panicor`, the device records in
`/var/lib/panicor` and the udev rule in `/etc/udev/rules.d/99-panicor.rules` stay. `dpkg -P` also
deletes the records and `panicor.toml`, but never key files.

## Files and device

You do not have to give any paths. The configuration is `/etc/panicor/panicor.toml`, created with
only `dry_run = true`; every value left out has its default. The identity is in `/etc/panicor`, the
device records are in `/var/lib/panicor`. All locations:
[control-concept.md](control-concept.md#3-standard-locations).

The dongle appears as `/dev/panicor`. Enrolment installs a udev rule for that name. The ESP32-C5
shares its USB ID `303a:1001` with other Espressif boards, so the rule also matches the dongle's
serial number.

## The setup wizard

`sudo panicorctl` opens the wizard while the setup is incomplete, that is until there is an
identity, an enrolled dongle, a valid configuration and an enabled, running service. After that it
opens the dashboard, which leads back to the wizard from its Overview. The seven pages group the
twelve steps of [control-concept.md](control-concept.md#4-the-wizard):

```mermaid
flowchart LR
  A[1 This machine] --> B[2 Identity and dongle] --> C[3 Detection] --> D[4 Protection rules]
  D --> E[5 Hardening] --> F[6 Review and dry run] --> G[7 Protect for real]
```

The progress is on the left, the questions of the page are on the right. Each value has one row; ✓
marks the recommendation for this kind of machine (laptop, desktop or server). The box below
explains the selected row: what it does, what it protects against and what it costs.

| Key | Action |
|---|---|
| **↑↓** | move |
| **←→**, **Space** | change a value in place |
| **Enter** | edit a number, run an action, or go to the next page |
| **a** | take every recommendation of the page |
| **x** | switch between Standard and Expert |
| **Esc**, **q** | back, leave |

- **What is written when:** creating the identity, enrolling the dongle (page 2) and accepting
  tuned thresholds (page 3) take effect at once. All other settings are only collected, shown
  together on page 6 and written there. If a value protects less than recommended, page 6 asks for
  a typed `yes`.
- **Page 7** switches from the dry run to protection after a typed `protect`.
- **Progress** is read from the system, so the wizard resumes at the first open page.
- **Detection:** the tuning shows the three phases (rest, allowed disturbances, movements that must
  trigger) as cards and the thresholds as old → new with their margin; **g** opens the live chart.
  The steps: [test-machine.md](test-machine.md#3-setup-and-dry-run).
- **Dry run:** a would-be trigger is logged and ends the service, which systemd does not restart.
  Arm it again with `sudo panicorctl arm`.

### Development boards

By default the wizard creates a project CA with the role *release*. Such a host accepts only
dongles that are locked down for good ([procedure](hardening.md#release-procedure-for-a-blank-board-planmd-c30b)),
and enrolling a development board fails with "this host's CA is a release CA". For a development
board, either

- answer **n** to "Project CA on this host?" when creating the identity (the dongle is then trusted
  by its pinned identity alone), or
- use the [unattended setup](#unattended-setup) with `role = "dev"`.

Do not use such a host identity for real protection.

## panicorctl after the setup

```
sudo panicorctl                   # the dashboard
panicorctl                        # read-only overview without root
panicorctl status [--json]        # the same for scripts
sudo panicorctl control --lines   # numbered menus, for small or simple terminals and scripts
```

| Section | Content |
|---|---|
| Overview | what needs attention, the recommended next step |
| Device | enrol, reconfirm, firmware update, USB path; Expert: prepare, signing keys, bootloader, the dongle's counters |
| Configuration | `panicor.toml` |
| Detection | live graph and tuning |
| Trigger, Page cache | which keys are wiped, timing, emptying the page cache |
| Physical access, Hardening | power button, suspend, lid, kernel settings |
| Service | arm, disarm, coordinated reboot and power-off |
| Events | armings, triggers, would-be triggers, refusals |
| Maintenance | move to another machine with a kit, remove panicor |
| Reference | SysRq keys, what stays in RAM |

Every value of `panicor.toml` is shown with what it does, what it protects against, what it costs,
the recommendation for this machine and its default. Standard shows the owner's decisions, Expert
also every timing, path and key. A change that lowers the protection needs a typed `yes`. Every
file change is shown and asked for, then written atomically.

Keys: **↑↓** or **j**/**k** move, **→** or **Enter** opens a section, **Enter** runs a step, **←**
goes back, **/** searches, **r** reads the system again, **PgUp**/**PgDn** scroll, **x** switches
Standard and Expert, **q** quits.

## Unattended setup

For test machines, VM tests and fleets, the wizard's steps from a TOML file:

```
sudo panicorctl setup --answers FILE
```
```toml
# The top-level keys must come before the first [section].
level = "standard"
profile = "server"             # laptop, desktop or server; default: detected
recommendations = true         # the recommended value for everything not given below
enable = true                  # start panicord now and at every boot
protect = false                # true: protect for real instead of the dry run
confirm_irreversible = false   # needed for enroll.burn_ecdsa_key

[identity]                     # used only if there is no identity yet
ca = true                      # false: no CA, the dongle is trusted by its pin alone
ca_name = "fortress"           # default: the hostname
role = "release"               # or "dev" for development boards

[enroll]                       # used only if no dongle is enrolled yet
port = "/dev/ttyACM0"          # default: /dev/panicor or the only dongle plugged in
burn_ecdsa_key = false         # IRREVERSIBLE: lets the dongle burn its key
udev_rule = true               # false: keep your own rule

[settings]                     # values of panicor.toml
"system.watchdog" = "/dev/watchdog0"

[hardening]
init_on_free = true            # kernel command line, takes effect after a reboot
```
The values pass the same checks as in the wizard. One that protects less than recommended is
reported as a warning. Implementation: `host/crates/panicorctl/src/control/setup.rs`.

## Arming and disarming

```
sudo panicorctl disarm               # until the next reboot
sudo panicorctl disarm --permanent   # also after a reboot, until you arm it again
sudo panicorctl arm                  # now
sudo panicorctl arm --permanent      # now, and after every boot
```
The same steps are at the top of the Overview and under *Service*.

- **Disarming** wipes nothing and powers nothing off. The command reports success only when panicord
  has really ended. Who disarmed is in the journal (`journalctl -t panicorctl`).
- **Arming** waits until the machine is protected, at most 15 seconds, and otherwise says why it is
  not. Keep the machine still meanwhile: movement while arming is an alarm.
- **The state** is ARMED, ARMED (dry run: only logs) or DISARMED. Only root can see whether
  a running panicor is armed: `sudo panicorctl status`.
- **Exit codes:** 0 done (or it was so already), 1 failed.

Disarming needs root and nothing else. `systemctl stop panicord` does the same without the check.

## Reboot and power-off while armed

```
sudo panicorctl reboot
sudo panicorctl poweroff
```
systemd stops every service in order and unmounts the filesystems, and the shutdown hook wipes the
disk keys at the very end. panicord is stopped last, so moving the machine meanwhile still
triggers. Both need root and work over SSH. Other ways to restart are refused or trigger; the
details, including why every press of the power button triggers, are in
[hardening.md](hardening.md#coordinated-reboot-and-power-off-planmd-c20-c22).

## Why it triggered

`journalctl -u panicord` and *Events* in `panicorctl` show the reason. After a real power-off it is
reported at the next start, on machines with UEFI
([how](hardening.md#the-reason-of-the-last-trigger-planmd-c49)).

| Message | Meaning |
|---|---|
| motion threshold exceeded | the dongle detected movement |
| motion seen by the host's own check of the telemetry | the host detected movement the dongle did not report |
| magnetic field outside the plausible range | a strong magnet or shielding near the sensor |
| sensor values frozen | the sensor delivers unchanged values: defective, replaced or emulated |
| sensor fault reported by device | sensor silent or faulty, or the tamper check failed |
| device disconnected or I/O error | dongle pulled out or USB connection lost |
| no valid telemetry within timeout | the dongle was silent for longer than `link.timeout_ms` |
| device closed the session, TLS error, protocol error | the secure connection ended or was disturbed |
| telemetry sequence gap or repeat, device uptime went backwards, device re-entered baseline while armed | the data stream is not continuous |
| telemetry lags behind the device clock | data arrives later and later, for example through a relay |
| epoch key challenge not answered correctly in time | the dongle did not prove its identity again in time |
| arming failed | the dongle was refused or faulty while arming; with red mode, every failed arming |
| power button pressed while armed, Ctrl-Alt-Del pressed while armed | somebody used the keys of the machine |
| suspend started while armed | something forced a suspend past the block |
| device plugged in while armed | new USB, Thunderbolt or PCI device (only with `trigger.on_hotplug`) |
| stop signal during a system shutdown or reboot (or not ruled out) | a shutdown that did not go through `panicorctl` |
| coordinated shutdown took longer than system.shutdown_cap_s | a service held up `panicorctl reboot` or `poweroff` |
| previous panicord ended while armed (crash, kill or OOM) | the service died while armed; the restarted one triggers |

If the service cannot arm and nothing points to an attack (for example, no dongle is plugged in),
it logs "arming failed, the machine is NOT protected" and tries again.

## panicord on the command line

systemd normally starts `panicord`. For checks by hand:

| Option | Effect |
|---|---|
| `--check` | validate the configuration, run the system checks, exit |
| `--dry-run` | never power off, whatever the configuration says |
| `--telemetry` | write every telemetry frame as CSV to standard output |
| `--config PATH` | another configuration file |

Exit codes: 0 disarmed, 1 configuration error, 2 arming failed (**not protected**), 3 triggered in
dry run.
