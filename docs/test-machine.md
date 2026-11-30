# Test machine: the real trigger (PLAN.md C35)

The real trigger wipes the dm-crypt keys and powers the machine off without syncing. It is
tested on a separate machine with nothing of value on it, never on the development machine.

The locked H2 devkit (serial `10:51:DB:60:C4:58`) can never be enrolled again: an NVS erase
needs esptool, and its ROM download mode is burnt off. It trusts exactly one host identity,
the one in `~/.panicor` on the development machine. That identity and the device record
therefore move to the test machine, which from then on is the dongle's **only** host. A
second host with its own copy of the record would see the other's sessions as "a session this
host did not start" and refuse.

```mermaid
flowchart LR
  D[development machine<br/>~/.panicor] -- "make-kit.sh: packages, host identity,<br/>device record, config, udev rule" --> K[(kit .tar<br/>holds host.key)]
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

## 1. Build the kit (development machine)

```
host/hwtest/make-kit.sh --retire
```
- **What it builds:** both packages from this tree, and a kit tar in `~/.panicor/move/` (mode 0600) containing:
  - the host identity, without `ca.key` and without the Secure Boot keys;
  - the device record;
  - `panicor.toml` with system paths, `device = "/dev/panicor"` and `dry_run = true`;
  - the udev rule for this dongle;
  - the hwtest tools and these docs.
- **`--retire`:** parks the record here (`records/moved-DATE/`), so this machine no longer arms the dongle.
- **WARNING:** the kit contains `host.key`. Transfer it over a trusted channel and delete it afterwards:
```
scp ~/.panicor/move/panicor-kit-17dbecc1ebbc4a3d.tar root@TESTMACHINE:/root/
rm ~/.panicor/move/panicor-kit-17dbecc1ebbc4a3d.tar          # after the install
```

## 2. Install (test machine)

```
tar -xf panicor-kit-17dbecc1ebbc4a3d.tar
sudo panicor-kit-17dbecc1ebbc4a3d/tools/install-kit.sh
rm -r panicor-kit-17dbecc1ebbc4a3d*                              # the copy of host.key
```
- **What it does:**
  - checks the kit's checksums;
  - installs the package with dpkg or pacman;
  - copies the identity (root only, `host.key` 0600) and the record (`/var/lib/panicor`);
  - installs the udev rule (`/dev/panicor`);
  - runs `panicord --check`.
- **What it leaves alone:** nothing is enabled, and an existing identity or record is never overwritten without `--force`.
- **Tools:** in `/usr/local/share/panicor-hwtest/`.

Plugging the dongle in counts a power-up (boot +1), which the record allows once per
session. The dongle was last powered on the development machine, so the first arming here is
an ordinary "power cycle".

## 3. Dry run and setup

```
panicorctl status
sudo panicord --config /etc/panicor/panicor.toml --dry-run        # ARMED; Ctrl-C disarms
sudo panicorctl control
```
In `control`:
- **Hardening:**
  - `init_on_free=1` (reboot afterwards);
  - `kernel.sysrq = 16`;
  - "Closing the lid respects the suspend block" (laptops);
  - the watchdog (`/dev/watchdog0`), if there is one.
  - Check that the IOMMU and Thunderbolt findings are green.
- **Detection → Tune thresholds, at the machine's real place** (not on a desk you type on):
  1. **r** rest for at least a minute; that's the environment measurement for `frozen_ms` and the field range.
  2. **d** allowed disturbances.
  3. **t** movements that must trigger.
  4. **a** proposes thresholds, **Enter** writes them.
- **Device → USB path and link timing:** the path is pinned at the first arming here (the dongle directly in a port, no hub). The round trip is pinned once at the first arming too.

Then the real thing:
```
sudo panicorctl control      # Configuration: Protect for real (dry_run = false)
sudo systemctl enable --now panicord
```

## 4. Tests

- **Second machine:**
  ```
  python3 listen.py udp
  ```
- **Test machine:** see `/usr/local/share/panicor-hwtest/poweroff-probe.sh` for the power-off routes alone. For the netconsole, `--netconsole IP` on the probe, or:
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
  Then fix the cause, or `sudo panicorctl control` → red mode off.
- **"Powered up outside this host" / "session this host did not start":** check the dongle, then:
  ```
  sudo panicor-provision reconfirm --dir /etc/panicor --record-dir /var/lib/panicor --port /dev/panicor
  ```
- **"The motion sensor was replaced or reprogrammed":** the BNO085's label differs from the pinned one. If you did that yourself, `reconfirm` accepts the new one.

## Firmware updates from now on

1. **Build and sign on the development machine** (the signing keys stay there):
   ```
   firmware/tools/secure.sh build release && firmware/tools/secure.sh sign release
   scp firmware/build-secure-release/signed/panicor.bin root@TESTMACHINE:/root/
   ```
2. **Install on the test machine:**
   ```
   sudo systemctl stop panicord
   sudo panicor-provision update --dir /etc/panicor --record-dir /var/lib/panicor --port /dev/panicor --image /root/panicor.bin
   sudo systemctl start panicord
   ```

## Moving it back

Run `make-kit.sh` on the test machine with `--from /etc/panicor` (the record there is the
current one), and install that kit on the other machine. Each machine must keep its own
`panicor.toml` paths, so check the copied `panicor.toml`.
