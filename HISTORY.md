# HISTORY

Security-motivated changes. Each entry states what was removed or changed and why.

## 2027-01-02 — own rustls provider, P-256 signatures only

**Before:** panicor took rustls' ready-made ring provider and replaced its cipher suites and key
exchange groups. The rest came along: certificate chains could be signed with P-384, Ed25519 or
RSA too, and such a key could be loaded as the host's own. rustls deprecated that provider
(0.23.48, ring has no post-quantum key exchange).

**Now:** `panicor-link/src/provider.rs` puts the provider together from rustls' ring parts, with
exactly what `docs/protocol.md` allows: X25519, two TLS 1.3 suites, ECDSA P-256 with SHA-256 for
handshakes and certificates, P-256 keys. Key bytes are still wiped after loading. ring stays the
host's only crypto library. Certificates made by panicor have always been P-256 with SHA-256.

## 2027-01-02 — a trigger right after the start could lose its power-off thread

**Before:** `Trigger::fire` set `fired` first and the start time after it. A step thread that was
just starting in between saw the trigger without its start time and panicked. In a release build
(`panic = "abort"`) that ends panicord before the power-off; systemd restarts it, and the armed
marker triggers again, so the power-off came late. Only a trigger fired while the threads are
still starting could hit it: "previous panicord ended while armed", not one fired once armed
(the threads are parked by then).

**Now:** the start time is set before `fired`, and the step threads cannot panic on it.
Regression test `fired_while_the_threads_start_still_powers_off`.

Found because a unit test hung (about 1 run in 1000).

## 2026-12-07 — the TEE's device-key operations could be raced by the app (C48, scan F9)

**Before:** ESP-TEE leaves the ECDSA peripheral's registers open to the app (only the Key
Manager is TEE-only), and app interrupts could run while panicor's TEE service drove the
peripheral with the eFuse device key. A compromised app could have changed the hash being
signed, or the exported public key that the certify policy compares against, and the TEE
returned the signature without checking it.

**Now:** every device-key operation in the TEE runs with machine interrupts masked (one core:
no app code runs meanwhile); the public key is exported twice and both exports must agree; a
signature is verified with the device key's public key over exactly the certified hash before
it leaves the TEE. Not changed: ESP-TEE's APM table (part of the pinned ESP-IDF).

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261205-151704/`, F9 2/3).

## 2026-12-06 — a replaced or emulated motion sensor could stay "quiet" (C48, scan F2)

**Before:** the host's frozen-values check (`detection.frozen_ms`) was off by default, so an
emulator or a replaced sensor sending constant values kept an armed host quiet.

**Now:** `frozen_ms = 600` by default (a real sensor changes its values within at most 120 ms at
rest, measured on the test machine); the simulator adds sensor noise like a real one. The
firmware pins the sensor's product ID (part number, firmware version, build) at its first start
after COMMIT (NVS blob `sensid`) and refuses another sensor as tampered.

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261205-151704/`, F2 2/3).

## 2026-12-06 — Alt+SysRq+B rebooted an armed machine past the key wipe (C48, scan F7)

**Before:** panicor only warned when `kernel.sysrq` allowed the reboot key (Debian's 438,
Ubuntu's 176). Someone at the keyboard of an armed machine could reboot it at once inside the
kernel: no trigger, no key wipe, no shutdown hook, the disk keys left in RAM across the warm
reset.

**Now:** the package ships `kernel.sysrq = 16` (`/usr/lib/sysctl.d/50-panicor.conf`), and
panicord, armed for real, clears the risky functions (4, 8, 64, 128) and restores the earlier
value at a clean disarm (not after a trigger).

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261205-151704/`, F7 2/2).

## 2026-12-06 — the power-button trigger watched only devices named "Power Button" (C48, scan F6)

**Before:** panicord picked the input devices for the power-button trigger by the name "Power
Button". Machines that send the power key through intel-vbtn, intel-hid or gpio-keys were not
watched, while logind was still told to ignore every power key: a press did nothing and a
4-second hold cut the power with the keys in RAM. Nothing told the owner.

**Now:** every input device whose key capabilities include KEY_POWER (bit 116 of
`capabilities/key`) is watched, keyboards with a power key included. When none is found,
arming logs a warning; the start-up checks and `panicorctl status` report the power button,
and the setup summary shows it on or off accordingly.

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261205-151704/`, F6 2/2).

## 2026-12-06 — the key wipe could silently leave devices out or be blocked by one device (C48, scan F1/F5)

**Before:** the wipe stage had 32 slots. At arming a device beyond them was dropped without a
word; slots of devices that were closed were never freed, so opening and closing devices while
armed used them up; and the trigger wiped the slots one after another on one thread, so one
device whose suspend never returned (in-flight I/O that never completes, e.g. a stalled FUSE
backing file a user set up through udisks) kept every later device's key in RAM.

**Now:** 64 slots; a selected device that gets no slot at arming fails the arming; each rescan
frees the slots of devices that are gone; at the trigger every slot is wiped in its own thread
at once. A slot's name and its prepared wipe have separate locks, so neither the rescan nor the
last scan at the trigger waits on a stuck wipe. The power-off stays bounded by `power_off_ms`.

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261205-151704/`, F1 2/2, F5 2/2).

## 2026-12-06 — the kit export's retire step followed a planted link (C48, scan F8)

**Before:** retiring a dongle after a kit export moved its records into `moved-<seconds>`,
created with `create_dir_all`, which accepts an existing link to a directory. A user who owned
the record directory could plant such links and make root move `*.rec`/`*.log` files into
any directory on the same filesystem.

**Now:** `fsutil::park` creates the directory with `mkdirat` (a taken name, link or not, moves
on to `<name>-<n>`) and moves the entries with `renameat` between descriptors opened with
`O_DIRECTORY|O_NOFOLLOW`.

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261205-151704/`, F8 2/3).

## 2026-12-06 — root wrote through a linked directory and copied a link's 0777 mode (C48, scan F3/F4)

**Before:** `fsutil::write_atomic` and `open_append` refused a link only as the last path
component. A user who replaced the record or configuration directory with a link to a
root-owned directory made root create the file there, owned by that user (the owner came
from `lstat` of the link). Replacing a file that was a link copied the link's mode 0777 to the
new root-owned file.

**Now:** the directory is opened with `O_DIRECTORY|O_NOFOLLOW` and the temporary file,
`fstatat`, `renameat` and the append all work relative to that descriptor; a new file takes the
owner of the real directory (`fstat`); anything but a regular file in place of the target
gets `new_mode`.

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261205-151704/`, F3 2/2, F4 2/3).

## 2026-11-30 — the shutdown hook could hang inside the key wipe (C35)

`panicorctl shutdown-hook`, the last step of every systemd reboot and power-off, dropped the
page cache and then suspended the dm-crypt root to wipe its key, without locking its own memory.
Dropping the cache also evicts the hook's own code pages; one of them read back from the
suspended root blocks for good. On the test machine (2026-11-30) two of about ten reboots hung
between "page cache dropped" and "keys wiped": the machine stayed powered, the root key
possibly still in RAM, until someone pressed Ctrl-Alt-Del or systemd's reboot watchdog reset
it (10 min). The hook now calls `mlockall(MCL_CURRENT | MCL_FUTURE)` first, as panicord does for
its trigger.

Found by the trigger tests on the test machine.

## 2026-11-30 — root wrote configuration files through planted links (C33 D5)

`control`'s `edit::write_atomic` (configuration and threshold changes, run as root) used the
fixed temporary name `.<name>.panicor-tmp`, opened with create+truncate and without
`O_EXCL`/`O_NOFOLLOW`, and never set an owner. For a `panicor.toml` in a user's directory
(`~/.panicor`) anyone who could write there could plant a link at the temporary name and have
root overwrite its target; every write also turned the file root-owned, and two writers
(tuning and a configuration step) shared one temporary file. Now `control` and the device
records use one function, `panicor_link::fsutil::write_atomic`: a temporary name unique to the
process and call, exclusive create without following links, mode and owner of the replaced
file set before writing, the temporary file removed on failure.

Found by the C33 review of panicord/control.

## 2026-11-30 — root followed planted symlinks in the record directory (C33 L1)

`Record::store` opened the fixed name `<id>.rec.tmp` with create+truncate, without
`O_NOFOLLOW`/`O_EXCL`, and then (since the same day) chowned it to the owner of the record.
Root (`panicord`, `panicorctl control`) writes records into a directory that may belong to an
ordinary user (`~/.panicor/records`). That user could plant `<id>.rec.tmp -> /etc/shadow`:
root truncated the target, wrote the record into it and handed it to the user, a local
privilege escalation. `Record::log` followed a planted `.log` link the same way (append).

Now: a stale or planted temp entry is removed (a symlink as the link itself), the file is
created exclusively with `O_NOFOLLOW`, its owner set before anything is written, the owner
read with lstat; the log is opened with `O_NOFOLLOW` and keeps the directory's owner.

Found by the C33 review of the link crate.

## 2026-11-30 — a second trigger caller could end the process before the power-off (C33 D1)

`Trigger::fire` returned at once for every caller after the first. When the monitor thread
fired (link timeout, e.g. after a resume), the main loop's next `fire` returned, and `run`
went on to close the hardware watchdog, clear the armed marker and exit with code 3 while the
wipe/power-off threads were still in their steps: the machine could stay on with keys in
RAM, nothing restarted the daemon. Now every caller waits until the power-off was issued
(for real none returns); the first reason is stored before the fired flag.

Found by the C33 review of panicord.

## 2026-11-30 — Release builds did not count power-ups (boot counter inside a log macro)

`app_main.c` incremented the boot counter as an argument of `ESP_LOGI`. Below the configured
log level ESP-IDF compiles the macro out together with its arguments; release builds log
warnings only, so a release dongle never counted a power-up. The host's detection of a
power-up outside the host (boot count in STATUS and in the session chain) did not work on any
release build. Development builds (info level) were not affected, which is why no test
caught it. Found on the H2 devkit with the first release build that ran on hardware
(C30e): after an update the device reported boot 0.

Fix: the increment is a statement of its own. `firmware/tools/check-log-side-effects.sh`
fails on calls with effects (store, keystore, eFuse, NVS, update, PSA, OTA) inside ESP_LOG
arguments; it runs before every `secure.sh build` and at the start of interop.

## 2026-11-30 — The device's "never an older bootloader" check compared the wrong version (C30c)

`update_ota.c` took the running bootloader's version from `esp_bootloader_get_description()`.
In an app that returns the app's own compiled-in copy (`CONFIG_BOOTLOADER_PROJECT_VER` of the
app's build), not the bootloader at offset 0. So the device-side refusal of an older
bootloader compared against a build setting, and UPDATE_STATE and the INFO report showed that
setting instead of the real bootloader. The host-side check (version recorded per dongle) was
unaffected. Found on the devkit after installing the ESP-IDF 6.1.1 bootloader: the 5.5.6 app
still reported version 1.

Fix: `update_bootloader_version()` reads the bootloader in flash
(`esp_ota_get_bootloader_description(NULL, ...)`); used by the check, UPDATE_STATE and INFO.
Verified on the devkit: version 2 reported after the 6.1.1 bootloader.

## 2026-11-29 — A short USB "disconnect" ended sessions silently (could trigger a power-off while armed)

ESP-IDF reports the USB-Serial-JTAG link as disconnected after 3 ms without a start-of-frame.
`usb_link` ended the session at the first such report, without a TLS alert. On the H2 devkit
this happened during flash writes: updates stalled at random points (3 of 9 attempts, the
device kept running, no reboot); while armed the same would look like a link loss to the
host, which powers the machine off. The earlier one-off findings "first update after refusals
timed out" and "one sensor timeout after reconfirm" match it.

Fix: a disconnect counts only after 200 ms without connection (`DISCONNECT_CONFIRM_MS`); a
real unplug still ends the session, and the host detects link loss on its own as before. Also
the driver's RX ring grew to 4096 bytes: ESP-IDF's RX interrupt drops a packet when the ring
is full (it ignores the result of `xRingbufferSendFromISR`), so the ring must hold the whole
update window. Verified on the devkit: 6 of 6 updates in a row (17-18 s each), before 3 of 9
failed. A host-side link trace (`PANICOR_LINK_TRACE=1`) showed the device simply stopping
(no partial frame, no alert), which led to the cause.

## 2026-11-29 — Release CAs arm only locked-down dongles; hosts prepare their own dongles (PLAN C30b, protocol v7)

Before, any enrolled dongle armed, whatever its security state: a development board (JTAG and
ROM download mode open, so its device key can be used by code loaded over USB) was trusted as
much as a locked-down one, and nothing on the host could tell them apart before enrolment.

Now:
- each CA has a role (`ca.role`): `init` creates `release` CAs, named after the host; `dev`
  only explicitly (and CAs from before, without the file);
- INFO carries a 32-byte security report read from the eFuses (protocol v7); a release CA
  enrols only a dongle whose report shows the release state (`SecurityReport::release_gaps`);
- `panicord` with a release CA refuses to arm, and exits, when STATUS lacks the release flags;
- `panicor-provision signing-key` / `prepare` (and the matching `panicorctl control` steps)
  give every host its own Secure Boot key plus an offline backup key and flash a blank H2 so
  that its single first boot locks it down (download mode included); no ESP-IDF needed.

The flags are reported by the dongle's firmware: the check stops mistakes (a development
board on a production host), the lockdown itself stops attackers.

## 2026-11-29 — A rolled-back firmware update was reported as confirmed (PLAN C29)

`panicor-provision update` treated the first session after the reboot as the confirmation when
the boot count had risen by exactly one. If the new image failed before counting its boot,
the bootloader started the previous image, which counted it: boot +1 as expected, and the
tool printed "confirmed" while the old firmware ran (a security fix silently not installed).

Fix: STATUS flag 6 "updated image not yet confirmed" (`esp_ota` state `PENDING_VERIFY` of the
running image, reported as before the session). `confirm_update` records the session either
way but only reports the update confirmed when the flag is set; otherwise it fails with
"rolled back". Covered by `rolled_back_update_is_not_confirmed` (simulator) and an interop
scenario (firmware session code); confirmed path verified on the H2 devkit.

Also: `secure.sh build` regenerates `sdkconfig` from the committed defaults on every build (an
old `sdkconfig` had kept secure version 0 after the defaults were raised to 1).

## 2026-11-29 — Signed firmware updates and anti-rollback; Secure Boot tested (PLAN C29, TODO-SEC 7)

**Before:** a released dongle could never be updated (no update path), so a security fix
meant a new dongle; Secure Boot would have accepted any older image signed with the project
key (TODO-SEC 7). The Secure Boot / flash encryption procedure was documented but never run.

**Now:** updates only inside an authenticated session with the pinned host
(`panicor-provision update`, protocol v6); the device checks size, SHA-256, the image and, with
Secure Boot, its signature against the burnt digest; images below the running or eFuse secure
version are refused (`BOOTLOADER_APP_ANTI_ROLLBACK`). A new image is kept only after an
accepted session within 60 s, otherwise rolled back. The host accepts exactly the update's
power-up, nothing more. Verified on the H2 devkit in development mode: unsigned and
foreign-key images refused, a signed one accepted, SECURE_VERSION 0 -> 1 burnt and a version-0
image refused. Partition table: two OTA slots instead of the factory slot.

## 2026-11-27 — Coordinated reboot/power-off; every orderly shutdown ends with the key wipe (PLAN C20-C22)

**Before:** a planned reboot while armed had to be preceded by `systemctl stop panicord`
(otherwise it triggered), and an orderly shutdown left the root volume key in RAM (measured,
C19). Ctrl-Alt-Del and the power button led to a trigger; 7 Ctrl-Alt-Del presses in 2 s forced
an immediate reboot past everything.

**Now:** `panicorctl reboot|poweroff` (root, checked by the kernel) for planned shutdowns;
panicord stays armed until it is stopped last; a shutdown hook wipes the keys at the end of
every systemd shutdown and turns halt/kexec into a power-off; logind refuses plain reboots
while armed; the power button and Ctrl-Alt-Del go through panicorctl;
`CtrlAltDelBurstAction=none`. Install packages for Debian and Arch replace `install.sh`.

## 2026-11-27 — Trigger: bounded sync, wipe and power-off; volumes opened while armed (PLAN C18)

**Before:** the trigger wiped the dm-crypt keys of the devices present at arming and called
`reboot(LINUX_REBOOT_CMD_POWER_OFF)`; a deadline thread was to power off after 100 ms if that
path hung. But only one thread was allowed to power off: if `reboot()` itself hung in the
kernel, the deadline thread did nothing. A dm-crypt volume opened after arming kept its key.

**Now:** three threads prepared at arming: the key wipe at once; sysrq `o` as soon as the wipe
is done, at the latest `power_off_ms` (800), with the power-off system call as a second route
`retry_ms` (700) later; `sync()` after the wipe. A sync before the wipe (first design) was
measured to delay the wipe by seconds under write load and is only optional (`sync_ms`). Both routes end in the kernel's power-off (power cut, no reboot); sysrq
works under kernel lockdown. Arming fails if neither route is available. dm-crypt volumes
opened while armed are covered (rescan every `rescan_ms` and once more at the wipe).
A clean `systemctl stop` while armed could trigger: systemd's SIGTERM to the whole cgroup also
killed the `systemctl is-system-running` query panicord runs to tell a stop from a shutdown,
and the unknown answer fails safe (trigger). Seen in 3 of 10 stops in the VMs. The unit now uses
`KillMode=mixed`, and a killed or empty query is repeated within its 2 s limit.

## 2026-11-26 — Crash-safe device record, session chain, epoch key challenge (PLAN C17, protocol v5)

**Before:** the host wrote its device record without syncing the directory, so a reset or
power loss shortly after arming could lose it (seen on btrfs in the VM tests). The host
then refused the device for good ("unknown session"), and the rule "session = recorded + 1"
could not tell such a lost write from a session by someone with a copy of the host key. The
epoch key was only proven once, in the TLS handshake.

**Now:**
- Record writes: temporary file, fsync, rename, fsync of the directory.
- Before CONFIG the host durably notes a random nonce; the device folds every session's nonce
  and boot count into a hash chain. The host accepts unrecorded sessions only if its own
  nonces explain the chain, and checks the boot steps along it, so lost writes are recovered
  while foreign sessions and power-ups elsewhere are still refused.
- While armed, the host challenges the epoch key every 5 s (signature over a random
  challenge); a wrong or missing answer is a trigger.

## 2026-11-26 — Trust epoch: a device reset destroys the trust (TODO-SEC 1, PLAN C14, protocol v4)

**Before:** the tamper flag and the "committed" lock lived only in NVS. Erasing NVS (ROM
download mode via the IO9 pad) and re-provisioning the device with its public certificate
and the host's public certificate fingerprint restored the trust and cleared the tamper flag.

**Now:**
- The device's TLS key is an epoch key EK, generated at every COMMIT and kept only in NVS.
  The eFuse identity key IK issues its certificate. The host pins IK (identity) and EK
  (epoch), so after an NVS erase every host refuses the device until an admin re-enrols it.
  The host counts the enrolments of each identity.
- IK certificates are constrained sub-CAs (pathLen 0, name constraint on the device's own
  name). They come from the project CA, which is now optional, or are self-issued by the
  device.
- STATUS carries boot, session and tamper counters plus security eFuse flags. The host
  refuses a boot jump (powered up elsewhere), an unknown session, a rollback and any tamper
  event; `panicor-provision reconfirm` accepts the state after a check.
- Release builds burn a one-time eFuse tamper marker (BLOCK3) on the first tamper event; it
  survives every erase, and enrolment then needs `--accept-tampered`.

## 2026-11-26 — A dying panicord no longer disarms quietly (TODO-SEC 5)

**Before:** if `panicord` died while armed (OOM killer, crash, SIGKILL) or was frozen
(SIGSTOP), nothing powered off. systemd restarted it after 2 s, and it armed again with a
new baseline wherever the machine now was.

**Now:**
- `OOMScoreAdjust=-1000` in the unit.
- An armed marker in `/run/panicor` (RuntimeDirectory, kept across restarts) exists exactly
  while armed and is removed only on an orderly end. A start that finds it fires the new
  reason `DaemonDied` instead of arming.
- An optional hardware watchdog (`system.watchdog`) is opened at arming and fed by the
  monitor thread, so a killed or frozen process resets the machine. If it is configured but
  cannot be opened, arming fails.

## 2026-11-26 — Magnetic threshold against moving without rotating (TODO-SEC 4, protocol v3)

**Before:** translation was only seen through linear acceleration (400 mm/s² with
debounce); sliding the machine smoothly without rotating it could stay below every
threshold.

**Now:**
- A fifth threshold `mag_delta_cut` (default 10 µT) on the difference between the
  uncalibrated magnetic field vector and its baseline. Indoors the field changes over a few
  decimetres.
- Reason bit 8 `magnetic`.
- Protocol v3 (breaking): CONFIG 32, STATUS 36, TELEMETRY 80 bytes with a 16-bit `reasons`
  field and `mag_delta_max_cut`.

## 2026-11-26 — No reset line to the BNO085 (C12)

**Before:** BNO085 NRST on ESP32 GPIO11 with a pull-up at the board edge (24.9 mm, mostly on
the bottom surface). Holding NRST low releases the BNO085 from the SPI bus, which is what an
emulator needs to take the bus over cleanly.

**Now:**
- NRST is on the ESP32's EN net: pulling it low resets the ESP32 too (an armed host
  triggers; an unarmed device runs nothing that could be fooled).
- The firmware resets the sensor with the SHTP reset command and puts it to sleep between
  sessions.
- WAKE moved to IO23 (6.7 mm). All pull-ups sit at their pads. No BNO line is longer than
  7.5 mm.

## 2026-11-26 — Tamper mesh check (PCB variant `h2-module-bottom-bno`)

**Before:** nothing detected someone opening the potted dongle while it was not armed and
wiring an emulator to the BNO085 bus (the BNO085 has no authentication).

**Now:**
- The board has a tamper mesh: one long line on In2.Cu under the module and the BNO085, from
  IO13 to IO14.
- The firmware (`tamper.c`, `pc_mesh.c`) drives a random 32-bit pattern plus fixed 1/0
  through it at boot and every 200 ms. The IN pull is set opposite to every bit, so opens,
  shorts to a rail and replayed patterns fail; a failed check is retried once against
  glitches.
- A failure stores a flag in NVS that the firmware never clears. It latches SENSOR_FAULT
  with the new reason bit 7 `tamper` (the armed host fires) and makes every later session
  answer STATUS 3 `tampered` (the host refuses to arm).

## 2026-11-26 — Device key moves from the ATECC608B to the ESP32-H2 eFuse ECDSA key

**Before:** ESP32-S3 with the P-256 device key in an ATECC608B Trust&Go on I2C. Trust&Go has
no I/O protection key, so the chip signs for any MCU it is wired to. Desoldering the SOIC-8
and putting it on a dummy board that always reports "quiet" gives a clone with the genuine,
pinned identity. Signing could also be driven over the exposed I2C bus.

**Now:**
- SoC ESP32-H2. The P-256 device key is generated by the firmware on the chip and burnt into
  a read-protected eFuse block (purpose `ECDSA_KEY`). Only this die's ECDSA peripheral can use
  it, and the die only boots signed firmware. No external secure element.
- All keys P-256; TLS 1.3 key exchange X25519 only.
- Protocol v2: GENKEY needs an explicit burn confirmation (`enroll --burn-ecdsa-key`), and an
  existing key is never replaced.

Alternatives rejected:
- ESP32-S3 or ESP32-C6 DS peripheral: RSA-only. The C6 with RSA-3072 stays the fallback.
- A software key: one firmware exploit gives a standalone clone.

Host tools and protocol v2 (commit `dfe14dc`), the firmware port (ATECC608B code, TinyUSB
and the ESP32-S3 target removed; `keystore_ecdsa.c` added) and the board (ESP32-H2-MINI-1,
no U5) are done. The release Secure Boot key is RSA-3072, because ESP-IDF flags ECDSA Secure
Boot on the H2 as insecure (hardware erratum). Not yet verified on hardware (`PLAN.md` C0,
C8).

## 2026-11-25 — A stop during a system shutdown no longer disarms (F1, CWE-863)

**Before:** while ARMED, any SIGTERM/SIGINT disarmed `panicord`
(`daemon.rs`: `if deps.stop.load(..) { .. return Ok(Outcome::Stopped) }`). systemd sends that
same SIGTERM on every reboot or poweroff, including ones that need no credentials
(Ctrl-Alt-Del on a VT, the logind reboot key, a greeter Restart). Such a reboot therefore
skipped the dm-crypt key wipe and the immediate power off, and the warm reboot left the keys
in RAM for a cold-boot read.

**Now:** a stop while ARMED asks PID 1 for its state (`systemctl is-system-running`, 2 s
limit, new `shutdown.rs`):
- `stopping`: fire the trigger with `Reason::Shutdown`;
- the state cannot be determined: also fire (fail closed);
- otherwise: disarm as before.

On hosts without systemd as init, the old behaviour is kept. The baseline phase is
unchanged.

**Consequence:** while armed, a planned reboot or poweroff (even by root) wipes the keys and
cuts power without sync. Run `systemctl stop panicord` first.

Found by a Claude Security scan (report `CLAUDE-SECURITY-20261121-223757/`, panel vote 2/3).
The patch was verified by an independent review and an adversarial review of the diff.
