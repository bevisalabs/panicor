# Hardening (release builds)

> **Irreversible.** The first boot of a release image burns eFuses: Secure Boot key digest,
> flash encryption key, JTAG disable, download-mode restrictions. Enrolment burns the device
> key. A wrong key or a lost signing key means a device that can never be updated again.
> Practise on a spare module. Nothing in this repository runs these steps automatically.

> **Target: ESP32-C5** v1.2 or newer (`firmware/sdkconfig.defaults.release`, ESP-IDF pinned in
> `firmware/idf-version`). The release configuration builds; the development configuration
> runs on the C5 devkit. The full release eFuse sequence: `docs/c5-release.md`. Anything marked
> VERIFY is checked on the first sacrificial board.

## What protects what

| Threat | Protection |
|---|---|
| Dummy device that reports "quiet" | P-256 identity key (IK) in a read-protected eFuse block, usable only by the ECDSA peripheral; the host pins IK and the device's epoch key, and checks the chain (against the project CA if used); IK's name constraint confines what it can issue |
| Clone with the genuine identity | The key never leaves the die: firmware generates it, burns it with purpose `ECDSA_KEY` (read-protected, purpose write-protected), and wipes it from RAM. There is no separate chip to desolder |
| Someone else's host talks to the device | Device pins the host certificate fingerprint (mutual TLS 1.3) |
| Replay or suppression of telemetry | TLS 1.3 record protection (X25519 key exchange), strictly increasing `seq`, host timeout `timeout_ms` |
| Unplugging the dongle, cutting the link | Host triggers on EOF, I/O error, TLS close or timeout while armed |
| Reflashing malicious firmware that uses the eFuse key | Secure Boot v2 (only signed images run), flash encryption, JTAG off, secure download mode |
| Reading the provisioning data from flash | Flash encryption and NVS encryption |
| Re-provisioning a stolen dongle over USB | `COMMIT` is final: provisioning mode refuses after commit; there is no USB command to undo it |
| Erasing NVS (download mode) and re-provisioning the device with its public certificates | The TLS key is an epoch key EK created at COMMIT, only in NVS; the host pins it. After an erase the device has a new EK: every host refuses it ("reset since enrolment") until an admin re-enrols it (PLAN.md C14, TODO-SEC 1) |
| Using the dongle elsewhere between two sessions, hiding tamper events | Boot, session and tamper counters since COMMIT in STATUS, compared with the host's device record: a boot jump, an unknown session, a rollback or any tamper event refuses arming; `reconfirm` after a check. One-time eFuse tamper marker (BLOCK3, release builds) survives every erase |
| Opening the potted dongle to feed the SoC fake sensor data | BNO085 under the module (bus = one via per signal between the packages) and a tamper mesh on an inner layer around it (PCB `h2-module-bottom-bno`). The firmware drives a random pattern through the mesh at boot and every 200 ms; a cut or short latches SENSOR_FAULT (tamper) while armed and is stored permanently in NVS, so the device refuses all later sessions (STATUS "tampered") |
| Moving the machine without rotating it | Fifth threshold `mag_delta_cut` on the magnetic field vector against the baseline (protocol v3) |
| Killing or freezing `panicord` while armed (OOM killer, crash, SIGKILL, SIGSTOP) | `OOMScoreAdjust=-1000`; an armed marker in `/run/panicor` makes the restarted daemon trigger instead of arming with a new baseline; optional hardware watchdog (`system.watchdog`) fed by the monitor thread resets the machine if the process dies or freezes |
| Accidental key burn during enrolment | GENKEY needs the "burn confirmed" flag (`enroll --burn-ecdsa-key`); the device refuses without it, and an existing key is never replaced |

Remaining risks:

- **ECDSA peripheral as a signing oracle.** Code running on the C5 can have the peripheral sign
  without reading the key. Secure Boot prevents foreign code. Unlike the ATECC608B there is no
  external bus to attach to.
- **Fault injection and side channels on the SoC** (lab-grade) are out of scope. Published
  fault-injection attacks against Secure Boot on other ESP32 variants exist; whether the C5
  is affected is VERIFY. Its bootloader enables the glitch reset; side-channel settings:
  `docs/c5-release.md`.
- **ECDSA erratum on the C5** (advisory AR2026-006, errata ECC-833): the ROM's ECDSA *Secure
  Boot* check can accept invalid signatures, so Secure Boot uses RSA-3072. The runtime ECDSA
  path is not affected: ESP-IDF's PSA driver range-checks r and s and powers the ECC block up
  before each verification (PLAN.md C41).
- **Tamper mesh limits.** There is no battery: while unplugged nothing is checked, and the
  next boot only sees damage that is still there. A carefully bridged or repaired line passes
  (no resistance measurement: the ~2.4 Ω line is below what the ADC resolves), and every via
  in the region is a hole in the mesh. Opaque hard potting makes both much harder. The flag
  lives in NVS: erasing NVS clears it, but also removes the provisioning, so the host pin
  check fails.
- **Software keystore** (development only): the key is in flash. With flash and NVS encryption
  it is protected against flash readout, but not against code running on the chip.
- **Daemon death:** between a kill and the restart (`RestartSec=100ms`) nothing watches the
  machine; without the hardware watchdog the trigger comes only with the restart. A watchdog
  reset is a reset, not the dm-crypt key wipe.
- **The host is the trust anchor.** `panicord` runs as root; `/etc/panicor/host.key` must be
  readable by root only. Keep `ca.key` offline after enrolling (panicorctl prints this
  reminder).

## eFuse key blocks (ESP32-C5: KEY0–KEY5)

| Use | Blocks | Note |
|---|---|---|
| Device key, purpose `ECDSA_KEY_P256` | 1 | burnt before the first secure boot (key stage of `prepare`; devkit: by hand) into KEY0; read- and write-protected |
| TEE storage key, purpose `HMAC_UP` | 1 | burnt by the key stage just before the device key, into KEY1; read- and write-protected |
| Secure Boot v2 digests (RSA-3072 host key and backup key) | 2 (3 slots) | the bootloader takes the next free blocks at the first secure boot (KEY2, KEY3); the third slot is revoked |
| Flash encryption, XTS-AES-128 | 1 | generated on the chip at the first secure boot (KEY4) |
| NVS encryption | 0 | keys in the `nvs_keys` partition, protected by flash encryption (`NVS_SEC_KEY_PROTECT_USING_FLASH_ENC`) |

That uses 5 of 6 blocks. Write-protection groups and the order of every burn:
`docs/c5-release.md`.

Other permanent effects on the C5:

- The ROM prints boot messages on USB-Serial-JTAG too. They only precede the firmware and
  the host resynchronises on the frame magic. Release boards turn them off by eFuse at the
  first start (PLAN.md C45); development boards keep them.
- The first secure boot write-protects RD_DIS: no read-protected key can be added afterwards.

## Development configuration (default)

No Secure Boot, no flash encryption, plaintext NVS, console on UART0 (GPIO23 RX, GPIO24 TX).
Flash through the board's USB (USB-Serial-JTAG) or UART.

The only irreversible step during development is the device key burn at the first
`enroll --burn-ecdsa-key`. It uses one key block and enables nothing else, so the module
stays fully reflashable. Later enrolments of the same module return the existing key, and
GENKEY never burns a second one. After `idf.py erase-flash`, the public key is recovered from
the eFuse key (`PLAN.md` C0b) before re-enrolment.

## Release configuration

`firmware/sdkconfig.defaults.release`, layered on top of the defaults:

| Option | Effect |
|---|---|
| `SECURE_BOOT_V2_ENABLED`, `SECURE_SIGNED_APPS_RSA_SCHEME` | RSA-3072 (PSS) signature check of bootloader and app. ESP-IDF marks ECDSA-based Secure Boot on the C5 as insecure (`SECURE_BOOT_V2_ECDSA_INSECURE`, advisory AR2026-006: the ROM can accept invalid signatures) and offers it only as a forced insecure option, so RSA it is. This key only signs firmware images; the TLS device key stays P-256 |
| `SECURE_BOOT_BUILD_SIGNED_BINARIES=n` | images are signed offline; the signing key never needs to be on the build machine |
| no `SECURE_BOOT_ENABLE_AGGRESSIVE_KEY_REVOKE` | with it, one failed signature check would revoke that key for good (C30: the board must stay updatable) |
| no `SECURE_BOOT_ALLOW_UNUSED_DIGEST_SLOTS` | the first boot burns one digest per bootloader signature (primary, and the backup key if `PANICOR_SIGNING_KEY_BACKUP` is set) and revokes the unused slots: nobody can add a key later, and a revoked slot never comes back |
| `SECURE_FLASH_ENC_ENABLED`, `SECURE_FLASH_ENCRYPTION_MODE_RELEASE` | XTS-AES-128 flash encryption (XTS-AES-256 would need the C5's withdrawn Key Manager), pseudo rounds HIGH, with a key generated on the chip, never readable; release mode also disables plaintext reflashing |
| `SECURE_BOOT_ALLOW_JTAG` off (default) | the bootloader permanently disables JTAG on the first secure boot, including the JTAG part of USB-Serial-JTAG. The USB serial part stays, because it carries the panicor link (VERIFY that it remains usable) |
| `NVS_ENCRYPTION` with `NVS_SEC_KEY_PROTECT_USING_FLASH_ENC` | provisioning data (certificates, host pin, committed flag, public key) encrypted with keys in the `nvs_keys` partition |
| `SECURE_DISABLE_ROM_DL_MODE` | ROM download mode permanently off (C30): no RAM loading, no flash access, no eFuse access, also no read-only check. Burnt on the first boot; the firmware reports the burnt eFuses in INFO instead (C30b) |
| `BOOTLOADER_APP_ANTI_ROLLBACK`, secure version 1 | as in the development configuration (one numbering for all boards) |
| `PANICOR_TAMPER_EFUSE_MARKER` on, except on devkits | `sdkconfig.defaults.devkit-c5` comes last and switches it off: the devkit "mesh" is a jumper wire (IO4–IO5), a loose wire would mark the die for good |
| `PANICOR_KEYSTORE_EFUSE_ECDSA` (default) → `MBEDTLS_HARDWARE_ECDSA_SIGN` | TLS signs through the eFuse key; also in development builds |
| `ESP_SYSTEM_PANIC_SILENT_REBOOT`, log level WARN | less information on the UART pins |

After the release image is flashed and booted once, the firmware can no longer be replaced
with plaintext images. Updates go over the authenticated panicor link instead
(`panicorctl` → Device → Update, PLAN.md C29): the image must be signed with the project key
(checked by `esp_ota_end` against the burnt digest), its secure version must not be below the
running one or the eFuse (anti-rollback), and it is written through the flash encryption by
the device itself. A new image boots "pending verify" and stays only after an accepted
session within 60 s; a reset before that rolls back (verified on the devkit 2026-11-29).

## Secure configurations and `firmware/tools/secure.sh`

| File | For |
|---|---|
| `sdkconfig.defaults.secure-dev` | development mode: Secure Boot v2, flash encryption *development*, NVS encryption, anti-rollback; JTAG, unused digest slots and plaintext ROM download (with encrypted writes) kept; eFuse tamper marker off |
| `sdkconfig.defaults.release` | release: as above, but flash encryption release, ROM download mode off, digest slots revoked, JTAG off, tamper marker on (not on devkits); the firmware turns off Secure Boot fast wake and the ROM messages (C45) |
| `sdkconfig.defaults.harden-devkit` | a secure development devkit that gets the hardening eFuses (side channel, recovery bootloader, anti-rollback; C41/C44) |
| `sdkconfig.defaults.locked` (over `harden-devkit`) | locked development (C45): fast wake off, USB and pad JTAG off for good (no re-enabling), ROM download mode → secure download mode (esptool can only write flash: no read-out, no espefuse, no encrypted writes; updates only over the link). Kept: flash encryption development mode, ROM messages, console |
| `sdkconfig.defaults.rev12` | development builds with the release's minimum chip revision v1.2 (C45) |

`firmware/tools/secure.sh` (settings in the gitignored `firmware/secure.env`, template
`secure.env.example`; one file per board via `PANICOR_ENV`) is the development tool:
`keygen`, `build dev|release`, `sign dev`, `efuse-check` (read-only, then resets the chip into
the app: `espefuse.py` alone leaves it in the ROM download mode), `flash-first dev` (checks
that the chip is still unsecured, refuses a chip with another serial, lists what the first
boot burns, needs the typed word `burn`, shows the eFuses before/after), `update dev|release`
(signed image over the link) and `export release DIR` (the unsigned release image set with
`flash.txt` and `SHA256SUMS`). `build` always starts from the committed defaults. Release
boards are never flashed with it: their host prepares them (below).

## Release procedure for a blank board (PLAN.md C30b)

Each host owns its dongle: its own CA (role `release`, named after the host), its own Secure
Boot signing key and an offline backup key. The project only ships the unsigned release
image set. Everything runs from `panicorctl control` (section Device) or by hand:

```mermaid
flowchart TD
  A["project: secure.sh build release + export release DIR<br/>(unsigned image set, flash.txt, keystage/)"] --> B
  B["host: init (CA 'panicor CA &lt;host&gt;', role release)"] --> C["signing-key: host key + backup key on a stick"]
  C --> D["prepare: chip, revision, eFuses read-only (must be blank), sign (bootloader with both keys),<br/>typed 'burn'"]
  D --> D2["C5: side-channel eFuses by espefuse"]
  D2 --> D3["key stage: plain image, GENKEY burns the TEE storage key (KEY1)<br/>and the device key (KEY0)"]
  D3 --> E["release set, first boot burns: Secure Boot (host + backup digests, other slot revoked),<br/>flash encryption release, JTAG off, ROM download mode off, RD_DIS locked"]
  E --> F["INFO security report: release state yes"]
  F --> G["enrol (the key exists; the C5 reads its public key back)"]
  G --> H["panicord arms only while STATUS shows the release flags"]
```

The device key comes first since PLAN.md C41 c.4: the first secure boot write-protects RD_DIS,
after which no read-protected key block can be added (the earlier order, enrolment after the
first boot, could not burn the key on a fresh board). The C5's full sequence with every
write-protection group: `docs/c5-release.md`.

In `sudo panicorctl`, level Expert (**x**), section Device, in this order:
1. *Create the host identity* (CA named after the host, role release);
2. *Create the firmware signing keys* (the backup key goes to another medium, e.g. a stick);
3. *Prepare a fresh dongle* (the release image set from `/usr/share/panicor/firmware`; burns
   the device key in its key stage);
4. *Enrol the dongle*.

Needs on the host: the esptool package (`esptool`, `espefuse`, `espsecure`) for `prepare` only;
no ESP-IDF. Key blocks afterwards: KEY0 device key, KEY1 TEE storage key, KEY2 host
digest, KEY3 backup digest, KEY4 flash encryption, KEY5 free; the unused digest slot revoked.

What stays possible: signed updates over the authenticated session (with the host key or the
backup key), the INFO security report before enrolment, the STATUS flags. What is gone:
esptool/espefuse, JTAG, plaintext or manually encrypted flashing, a third signing key.

## Bootloader update (PLAN.md C30c)

The bootloader can be replaced over the link (update mode, `UPDATE_BEGIN_BOOTLOADER`), from
`panicorctl` (Expert, Device -> "Update the dongle's bootloader"). What protects it:

- only a bootloader signed with a key whose digest is burnt runs (the ROM checks it at every
  boot; the dongle checks it before copying);
- the host signs it with its key **and** the backup key and refuses images with fewer
  signatures than the dongle trusts keys (`secure_boot_digests.txt`): after a revocation of
  slot 0 the bootloader still verifies with the backup key;
- never older: the dongle refuses a version below the running one, the host one below the
  version it installed (device record `bootloader_version`);
- only while the running app is confirmed (the passive app slot is the staging area; the
  previous app image is gone afterwards).

With a recovery bootloader (C5 boards prepared since PLAN.md C41: the firmware copies the
bootloader to 0x3F0000 and burns its sector) the dongle writes the recovery slot first, then
the primary one: a power loss during either copy leaves one valid bootloader. Bootloader
anti-rollback in ROM refuses bootloaders below the eFuse version; the dongle refuses to install
one. Without a recovery bootloader a power loss during the copy (about 0.5 s) leaves a release
board unbootable for good; a development board can be reflashed over USB.

## Host side

- Run `panicord --check` and fix its warnings: memory encryption (SME/TME), `init_on_free=1`,
  no unencrypted swap, suspend handling (`inhibit_suspend`).
- `dry_run = true` until you have watched a dry-run trigger (`panicord --dry-run`) and are sure
  the thresholds do not trigger spuriously. Set `dry_run = false` only after that.
- The trigger (PLAN.md C18): the dm-crypt key wipe at once; the power-off with sysrq `o` as
  soon as the wipe is done, at the latest `power_off_ms` (800) after the trigger; the power-off
  system call `reboot(LINUX_REBOOT_CMD_POWER_OFF)` if the machine still runs `retry_ms` (700)
  later; `sync()` after the wipe for unencrypted filesystems, without delaying the power-off.
  Measured in the VMs under write load: wipe done after 11–140 ms (median, max 412 ms); a sync
  before or alongside the wipe delayed it by up to 16 s, because the suspend the wipe needs
  waits for every write already sent to the disk. `sync_ms > 0` syncs first anyway (bounded). Both routes end in the kernel's ACPI/PSCI
  power-off (power is cut), neither is a reboot. sysrq through `/proc/sysrq-trigger` works for
  root regardless of `kernel.sysrq` and of kernel lockdown. Arming fails if neither route is
  available (`--check` shows them).
- Third stage: the hardware watchdog (`system.watchdog`, recommended). It is no longer fed
  once the trigger fires; if neither power-off route worked, it resets the machine after
  `watchdog_timeout_s` (validated to be longer than `power_off_ms + retry_ms`). A reset keeps
  RAM powered, so it only comes after both power-off routes, but it beats a hanging machine.
- dm-crypt devices opened while armed are covered too (`dm_crypt = "all"`, checked every
  `rescan_ms` and once more at the wipe).
- What the key wipe cannot protect: a disk that unlocks itself through the TPM without a PIN
  (the thief just boots again), copies in freed memory (`init_on_free=1`), plaintext in an
  unencrypted swap or hibernation image.
- While armed, a stop during a system shutdown or reboot triggers instead of disarming
  (`HISTORY.md`, F1). Use `panicorctl reboot` or `poweroff` for a planned one (below).

### What stays in RAM after a reboot, a power-off and the trigger (PLAN.md C19)

Measured 2026-11-27 in the test VMs (`host/vmtest/ramdump-exp.sh`): the root volume key read
with `cryptsetup luksDump --dump-volume-key`, a file with a random marker text in the page
cache, then a RAM dump and a search for both XTS key halves (raw and as expanded AES-256
schedule) and the marker. Reboot: dump at the next boot's LUKS prompt, before unlocking.
Power-off and trigger: dump of the stopped VM (QEMU `-no-shutdown`), i.e. RAM exactly as at
the power cut, without decay.

| Scenario | Debian 13 (LVM in LUKS): key | Arch (btrfs on LUKS): key | Plaintext (both) |
|---|---|---|---|
| running, unlocked | yes | yes | yes |
| `systemctl reboot`, next boot | yes in 1 of 2 runs | no (1 run) | yes, complete |
| `systemctl poweroff`, at the power cut | yes (2 of 2) | no (1 run) | yes |
| panicord trigger (wipe + sysrq `o`) | no (2 of 2) | no (1 run) | yes |

- The orderly shutdown does not wipe the root key: neither system has a shutdown initramfs
  ("exitrd", `/run/initramfs/shutdown`), so the root volume cannot be closed. Whether the key
  survives a reboot is chance (whether the next boot overwrites that memory). Arch's result
  has no explanation yet and is not to be relied on.
- The trigger removed the key (raw and expanded) every time.
- Decrypted file contents in the page cache survive every scenario, the trigger included, and
  a warm reboot completely. Only memory encryption with a per-boot key (TME/SME), a RAM
  overwrite by the firmware (UEFI MOR) or, after a power cut, the decay of the RAM remove them.
- Limits: QEMU's reset does no memory training and its RAM does not decay, so real hardware
  loses more, not less. Measuring that needs a RAM dumper booted from USB.

### Coordinated reboot and power-off (PLAN.md C20-C22)

- `panicorctl reboot|poweroff` (root only: the kernel reports the peer uid of the control
  socket `/run/panicor/ctl`) announces the shutdown; panicord accepts it once systemd has
  queued the matching target, within 10 s. The shutdown is started through PID 1 directly
  (`systemctl start reboot.target --job-mode=replace-irreversibly`): logind refuses even
  root's `systemctl reboot -i` while panicord's block inhibitor is active.
- panicord is ordered before `basic.target` and therefore stopped after every normal service;
  until then motion still triggers. A coordinated shutdown that is still running after
  `system.shutdown_cap_s` (120) triggers.
- The shutdown hook runs on every systemd shutdown, also unannounced ones and without
  panicord: drop the page cache, key wipe of every dm-crypt device, UEFI MOR (also set by
  `panicorctl reboot` beforehand, while efivarfs is writable), then the reboot/power-off
  itself after 1 s for the other hooks, because systemd's final `sync()` blocks on the suspended
  root volume (systemd 262 waits 30 s per attempt and kills leftover processes).
  `halt` and `kexec` become a power-off. The action comes from `$1` (systemd 257), or, as
  systemd 262 passes nothing, from PID 1's command line (`systemd-shutdown VERB`).
- Caught paths while armed: logind block inhibitor (root's interactive `systemctl reboot` and
  the desktop are refused with a pointer to panicorctl), the power button (panicord reads the
  input device, logind leaves it alone; every press triggers, C37: an ACPI button reports
  press and release together, so a tap and a hold, which ends in the controller's power cut
  after ~4 s with the keys in RAM, cannot be told apart), suspend (blocked by
  default, the lid switch respects the block through the package's logind drop-in, a suspend
  that ignores the block triggers through the systemd-sleep hook; C36), Ctrl-Alt-Del (`ctrl-alt-del.target` runs
  `panicorctl ctrl-alt-del`: armed = trigger, C37, otherwise reboot; `CtrlAltDelBurstAction=none`).
  While armed the coordinated power-off is only `panicorctl poweroff` / `reboot` (root).
  Alt+SysRq+B cannot be caught (the kernel reboots before user space runs), so it is switched
  off (C48, scan F7): the package ships `/usr/lib/sysctl.d/50-panicor.conf` with
  `kernel.sysrq = 16` (sync only), and panicord, armed for real, clears the reboot, signal, SAK
  and dump functions in `/proc/sys/kernel/sysrq` and restores the earlier value at a clean
  disarm (never after a trigger; after a crash it stays cleared). `--check` still warns about a
  risky value.
- RAM after the shutdown with the hook installed (`ramdump-exp.sh`, PKG=1), Debian and Arch:
  root key gone after `systemctl reboot` and `systemctl poweroff` (raw and expanded); the
  plaintext marker gone as well only with `init_on_free=1` (0 of ~2000 copies, otherwise ~2000).
  So: set `init_on_free=1` on the kernel command line (`--check` warns).
- Kernel lockdown (`lockdown=confidentiality`, the strictest mode) restricts nothing panicor
  uses: the real trigger (sysrq `o`), the coordinated shutdown, the hook and the RAM results
  are the same (PLAN.md C23). The trigger itself leaves the plaintext of the page cache in RAM
  (it powers off at once and never frees it); only the coordinated shutdown removes it, with
  `init_on_free=1`.
- Tested in the VMs (`vmtest.sh NAME --coord`, 43/43 on both): coordinated reboot and power-off with a
  workload service (stopped in order, data written right before intact, no fsck errors,
  re-armed after the boot), motion during the shutdown, the PID 1 bypass, power button,
  Ctrl-Alt-Del armed (trigger) and not armed, the cap, the hook without panicord, removal while armed,
  purge and reinstall.

### Emptying the page cache in the trigger (PLAN.md C24, C26: implemented, `trigger.drop_cache`)

| Cached file data | drop_caches, kernel default | with init_on_free=1 (zeroed) |
|---|---|---|
| ~0.1-0.2 GB | 25-49 ms | 58-86 ms |
| ~0.4-0.5 GB | 28-87 ms | 144-244 ms |
| ~1.2-1.3 GB | 33-210 ms | 374-640 ms |

(VMs with 2 GB RAM; Arch is faster than Debian, larger folios on btrfs.) Effect, RAM dump after
the trigger with init_on_free=1: file data already on disk 2000 -> 11-19 copies; data written
shortly before and not yet on disk unchanged (~2000: the kernel cannot drop dirty pages, and
after the wipe they cannot be written any more); without init_on_free no effect.

### kernel.sysrq (magic SysRq keys on the keyboard)

A bit mask; it only controls the keyboard (Alt+SysRq+key). panicord's power-off through
`/proc/sysrq-trigger` works whatever the value is.

| Bit | Keys | Function | Risk at the keyboard of an armed machine |
|---|---|---|---|
| 1 (alone) | all | everything below | maximum |
| 2 | 0-9 | console log level | none |
| 4 | K, R | SAK (kill every process on the console), raw keyboard off | can kill the screen locker or display server |
| 8 | P, T, M, W ... | debug dumps to the console | shows system state on the screen |
| 16 | S | sync all filesystems | none |
| 32 | U | remount everything read-only | disruption only |
| 64 | E, I, F | SIGTERM / SIGKILL to all processes, OOM kill | kills panicord; a gap until its restart triggers |
| 128 | B, O | immediate reboot / power-off | B: warm reboot with the keys in RAM, not catchable by panicord |
| 256 | N | renice real-time tasks | none |

Defaults: Debian 438 (= 256 + 128 + 32 + 16 + 4 + 2: open), Arch 16 (sync only). Recommended:
`kernel.sysrq = 16` as on Arch (`panicorctl control` writes `/etc/sysctl.d/99-panicor.conf`);
0 switches the keyboard SysRq off, 48 keeps sync + remount read-only. Never 1, 64 or 128.

Implemented (C26): `trigger.drop_cache = "auto"` (default: only with init_on_free=1) empties the
page cache after the wipe; the power-off waits for it, at the latest `power_off_ms`. RAM dump
after the production trigger: root key gone, file data on disk 2000 -> 15-21 copies, unwritten
data stays. `panicorctl control` shows the estimate for this machine (page cache, unwritten
amount, measured or estimated rate, how much `power_off_ms` covers, which value covers all).

## Dongle power-ups between sessions (PLAN.md C47)

The dongle counts every power-up; the host keeps the count in the device record, and every
power-up between two of its sessions beyond the first is logged (journal and record log), for
later checks. Refusing a dongle for that is optional (user decision 2026-12-05):
`[link] power_ups = "any"` (default) accepts any number; `"one"` accepts one per session gap (a
plug-in or a start of the machine) and refuses more, which triggers. Some machines power the USB
port twice on a cold start (the test machine: +2 per switch-on), where "one" refuses the dongle
after every switch-on. "one" detects offline attacks that need power (fault injection, probing
while the machine is off); with "any" only the session chain (foreign sessions), the tamper
counter, rollback and attestation stay. Allowed with a release CA either way.

## The reason of the last trigger (PLAN.md C49)

A trigger powers the machine off before journald writes its last lines, and the record log is on
the encrypted root that the wipe suspends. So panicord keeps the reason in a UEFI variable
(`PanicorLastTrigger-5d9e3c1a-7b2f-4e8d-a6c4-1f0b9e2d7c35` in efivarfs), written in parallel with
the wipe; the next start reports it in the journal ("the last trigger … was: …") and in the
device record log (`TRIGGER (at unix time …): …`) and deletes it. Without UEFI there is none.
