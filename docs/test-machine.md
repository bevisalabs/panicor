# Test machine: the real trigger (PLAN.md C35)

The real trigger wipes the dm-crypt keys and powers the machine off without syncing. It is
tested on a separate machine with nothing of value on it, never on the development machine.

Written for the locked ESP32-H2 devkit (serial `10:51:DB:60:C4:58`), which stays on protocol
v10 since the H2 was dropped (PLAN.md C42); the procedure is the same for a C5 release board.
That devkit can never be enrolled again: an NVS erase
needs esptool, and its ROM download mode is burnt off. It trusts exactly one host identity,
the one in `~/.panicor` on the development machine. That identity and the device record
therefore move to the test machine, which from then on is the dongle's **only** host. A
second host with its own copy of the record would see the other's sessions as "a session this
host did not start" and refuse.

```mermaid
flowchart LR
  D[development machine] -- "panicorctl → Maintenance → Export:<br/>host identity, device record, config, udev rule" --> K[(kit .tar<br/>holds host.key)]
  D -- "host/dist.sh: the package" --> T
  K -- "scp / wiped stick" --> T[test machine<br/>/etc/panicor, /var/lib/panicor]
  D -. "signed firmware images only<br/>(ca.key and Secure Boot keys stay)" .-> T
  T -- netconsole UDP 6666 --> L[second machine<br/>listen.py]
```

## Prerequisites

- **Test machine:** Debian 13+ or Arch, systemd, x86_64.
  - A test install with nothing of value.
  - Ideally a LUKS root or a LUKS data volume, so the key wipe has something to wipe.
  - On a laptop: a free USB-A port for the dongle.
- **Second machine** on the same network for `listen.py`: it timestamps the kernel log up to "reboot: Power down". A serial console also works.
- **Optional:** a power meter (standby watts tell whether the power is really off).

## 1. Export the kit (development machine)

```
host/dist.sh                       # the packages
sudo panicorctl                    # Maintenance → Move to another machine: export a kit
```
- **What the kit holds:** one tar (0600):
  - the host identity, without `ca.key` and without the Secure Boot keys;
  - the device records;
  - `panicor.toml` in dry run, with the standard paths;
  - the udev rule;
  - checksums.
- **Retire:** the export offers to park the records here (`records/moved-…`), so this machine no longer arms the dongle.
- **WARNING:** the kit contains `host.key`. Transfer it over a trusted channel and delete it after the import:
```
scp host/dist/panicor-*.pkg.tar.zst /root/panicor-kit-*.tar root@TESTMACHINE:/root/
scp host/hwtest/listen.py host/hwtest/poweroff-probe.sh root@TESTMACHINE:/root/     # test tools
```

## 2. Install and import (test machine)

```
sudo pacman -U /root/panicor-*.pkg.tar.zst          # Debian: sudo dpkg -i panicor_*.deb
sudo panicorctl                                     # Maintenance → Take over from another machine: import a kit
rm /root/panicor-kit-*.tar                          # the copy of host.key
```
- **What the import checks:**
  - only the names a kit holds, no links, no `..`;
  - the checksums.
- **What it never does silently:**
  - replace a different `host.key` or device record: that needs a typed `replace`;
  - overwrite an existing `panicor.toml`: the kit's copy goes to `panicor.toml.kit`.
- **Nothing is enabled.**

Plugging the dongle in counts a power-up (boot +1), which the record allows once per
session. The dongle was last powered on the development machine, so the first arming here is
an ordinary "power cycle".

## 3. Setup and dry run

`sudo panicorctl` continues with the setup wizard at the first open step:
- **Machine profile** and **Physical access and hardening:**
  - `init_on_free=1` (reboot afterwards);
  - `kernel.sysrq = 16`;
  - the watchdog (`/dev/watchdog0`), if there is one;
  - check that the IOMMU and Thunderbolt findings are green.
- **Detection, at the machine's real place** (not on a desk you type on):
  1. **r** rest for at least a minute; that's the environment measurement for `frozen_ms` and the field range.
  2. **d** allowed disturbances.
  3. **t** movements that must trigger.
  4. **a** proposes thresholds, **Enter** writes them.
- **USB path:** pinned at the first arming here (the dongle directly in a port, no hub).
- **Dry run:** the service starts in dry run; Events lists every would-be trigger.
- **Protect for real:** after at least 5 minutes without a would-be trigger.

## 4. Tests

- **Second machine:**
  ```
  python3 listen.py udp
  ```
- **Test machine:** see `/root/poweroff-probe.sh` (copied in step 1) for the power-off routes alone. For the netconsole, `--netconsole IP` on the probe, or:
  ```
  modprobe netconsole netconsole=@/,6666@IP/
  ```

Record the results in `hardware-tests.md` (sections 1.5 and 1.7; one row per test and machine).

| # | Test | Pass |
|---|---|---|
| 1 | Power-off routes alone: `poweroff-probe.sh --yes sysrq` / `syscall`, idle and `--load`, 10× each | power really off every time; note go → "Power down" |
| 2 | Armed, move the dongle 10× (idle, and with the probe's writers) | `panicor: TRIGGER` → power off within `power_off_ms` + the measured "Power down" time |
| 3 | Armed, pull the dongle | trigger (link lost) |
| 4 | `kill -9 $(pidof panicord)` while armed | the restart triggers "previous panicord ended while armed" |
| 5 | `system.watchdog` set, `kill -STOP` while armed | reset after `watchdog_timeout_s` |
| 6 | Close the lid / `systemctl suspend` while armed | no suspend (with the lid step done); without it: the resume triggers. Note: closing the lid usually triggers by itself (the lid magnets change the field at the dongle) |
| 7 | `trigger.on_hotplug = true`, plug a USB stick while armed | trigger (hotplug) |
| 7b | `trigger.on_hotplug = true`, unplug a USB device that was there at arming (the mouse), plug another into the same port | trigger (hotplug, "replaced"); unplugging alone: no trigger |
| 8 | `system.red_mode = true`, boot without the dongle | trigger at boot; recovery below |
| 9 | `panicorctl reboot` / `poweroff` | coordinated: keys wiped by the shutdown hook, no trigger |
| 9b | Power button while armed (any press) | trigger ("power button pressed while armed"): key wipe and power-off at once |
| 9d | Ctrl-Alt-Del while armed / not armed | armed: trigger ("Ctrl-Alt-Del pressed while armed"); not armed: reboot |
| 9c | `systemctl suspend -i` while armed (ignores the block) | the systemd-sleep hook holds the suspend, panicord triggers ("suspend started while armed") |
| 10 | Power cut 1 s after ARMED (`echo o > /proc/sysrq-trigger`; the button triggers), boot, arm again | arms without `reconfirm` (the pending nonce explains the session) |
| 11 | After a trigger: boot, check the disk key is gone from RAM | `hardening.md`: what stays in RAM (needs init_on_free=1) |

## Recovery

- **The machine triggers at every boot** (red mode without the dongle, or a refusal that triggers): at the boot menu, add to the kernel command line:
  ```
  systemd.mask=panicord.service
  ```
  Then fix the cause, or `sudo panicorctl` → Service → red mode off.
- **"Powered up outside this host" / "session this host did not start":** check the dongle, then `sudo panicorctl` → Device → *Accept the dongle's current state (reconfirm)*.
- **"The motion sensor was replaced or reprogrammed":** the BNO085's label differs from the pinned one. If you did that yourself, *reconfirm* accepts the new one.

## Firmware updates from now on

1. **Build and sign on the development machine** (the signing keys stay there):
   ```
   firmware/tools/secure.sh build release && firmware/tools/secure.sh sign release
   scp firmware/build-secure-release/signed/panicor.bin root@TESTMACHINE:/root/
   ```
2. **Install on the test machine:** `sudo panicorctl` → Device → *Update the dongle's firmware*, image `/root/panicor.bin`. panicord is stopped meanwhile and started again afterwards.

## Moving it back

On the test machine, Maintenance → Export (with the records retired there); on the other
machine, Maintenance → Import. An existing `panicor.toml` there is kept; compare it with the
kit's `panicor.toml.kit`.
