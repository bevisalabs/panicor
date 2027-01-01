# Hardware test plan

Everything that so far is only built, simulated or read from documentation, and has to be
checked on real hardware. Each test names its pass criterion and where it comes from
(`PLAN.md` step, `TODO-SEC.md` item, or a VERIFY note). Fill in the result column as you go.

**Order matters.** Sections 1–2 are reversible. Section 3 burns eFuses (irreversible, one
key block per board). Section 5 turns a board into a production device: use a board you can
spare. Keep one devkit unburnt for development.

Hardware: Ulegqin ESP32-H2 board (ESP32-H2FH4S), Ulegqin BNO085 breakout, ESP32-C6 board
(fallback), later the panicor PCB. Wiring: `docs/sensor-wiring.md`.

## 1. Devkit, no eFuse burns (software-key build `sdkconfig.defaults.swkey`)

### 1.1 USB link (PLAN C0c)

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | `lsusb -v`: VID/PID and serial string | `303a:1001`, serial = MAC in the format the udev rule expects (`AA:BB:CC:DD:EE:FF`) | |
| 2 | Open/close the port 20× with `panicor-provision info` while watching the console | no chip reset, no download mode: opening toggles neither DTR nor RTS in a harmful way | |
| 3 | 50 Hz telemetry for 10 min (`panicord --dry-run --telemetry`) | no sequence gaps, no timeouts | |
| 4 | Host closes and reopens the port during a session | device resets the session, next HELLO works | |
| 5 | Unplug while armed (dry run) | trigger "device disconnected" within `timeout_ms` | |

### 1.2 BNO085 over SPI (PLAN C0e, C12)

Wire the breakout as in `docs/sensor-wiring.md` (WAKE on GPIO23, RST to the board's EN or left
on the breakout pull-up, GPIO13–GPIO14 jumper for the mesh).

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Boot log: product ID | part number and firmware version logged | |
| 2 | Session start: software reset (no RST GPIO) | "reset complete" seen, no stale one taken; log the **reset cause** (expected "internal", VERIFY) | |
| 3 | 50 sessions in a row (arm, disarm) | every software reset works; no "unsolicited reset" fault during a session | |
| 4 | Between sessions: sleep command | current drops (measure); next session wakes and resets the sensor | |
| 5 | Power-up with the sensor already running (ESP32 reset only, e.g. EN button) | drain + reset works, first session clean | |
| 6 | Report 0x0F (uncalibrated magnetic field) | 16-byte report, Q4, values plausible (25–65 µT magnitude) (VERIFY in `bno08x_proto.c`) | |
| 7 | CPU load and latency at 100 Hz sensor rate with TLS (C0e) | idle time left; telemetry latency < 1 frame | |
| 8 | Console on GPIO24 TX only, GPIO23 used as WAKE | logs work; no garbage input effects | |

### 1.3 Detection tuning

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Laptop on a desk, armed 8 h (dry run, telemetry CSV) | no false trigger | |
| 2 | Noise of `mag_delta_max_cut` while still | well below 1000 (10 µT); note the maximum | |
| 3 | Slide the laptop 30 cm without rotating it, slowly | trigger: `magnetic` (or accel) | |
| 4 | Phone placed next to the dongle, speaker playing | note whether `magnetic`/`orientation` trigger; tune thresholds | |
| 5 | Lift, tilt, rotate | trigger gyro/tilt/orientation as configured | |

### 1.4 Tamper mesh check (PLAN C11; devkit: GPIO13–GPIO14 wire)

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Boot with the wire | "mesh intact, checked every 200 ms" | |
| 2 | Pull the wire during a session | SENSOR_FAULT `tamper`, armed host triggers | |
| 3 | Reconnect, reboot | STATUS "tampered", host refuses to arm (flag persistent) | |
| 4 | Wire to GND or 3V3 instead | detected | |
| 5 | Feed IN from another GPIO with a fixed pattern | detected (random pattern) | |
| 6 | ESD gun / touching the wire (if available) | no false latch (one retry) | |
| 7 | `idf.py erase-flash` | flag gone (dev build) | |

### 1.5 Host machine

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Real trigger (not dry run) on a test machine with dm-crypt | key wipe, power-off within `power_off_ms` (+ the firmware's power-off time) | |
| 2 | `inhibit_suspend = true`, close the lid while armed | no suspend | |
| 3 | `kill -9 panicord` while armed (TODO-SEC 5) | restart after 2 s triggers "previous panicord ended while armed" | |
| 4 | `system.watchdog = "/dev/watchdog0"`, then `kill -STOP` while armed | machine resets after `watchdog_timeout_s`; with systemd `RuntimeWatchdogSec` set, arming fails | |
| 5 | Disarm with the watchdog configured | no reset (magic close works with this driver; check `nowayout`) | |
| 6 | `OOMScoreAdjust` | `/proc/$(pidof panicord)/oom_score_adj` is -1000 | |
| 7 | Power-cut the host 1 s after ARMED (PLAN C17), boot, arm again | arms without `reconfirm` (pending nonce explains the session); `.rec` has an empty `pending` afterwards | |
| 8 | Same, but plug the dongle into a second machine with a copy of the host key in between | refused: "session this host did not start" | |

### 1.6 Session chain and epoch key challenge (PLAN C17, protocol v5)

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Time of one EK signature in the signer task (log around `mbedtls_pk_sign`) | note it; well below `challenge_timeout_ms` (2000) | |
| 2 | 50 Hz telemetry with `challenge_interval_ms = 1000` for 10 min | no sequence gap, no timeout: signing (priority 3) does not delay the link task | |
| 3 | Time of the session NVS write at CONFIG (one 68-byte blob) | note it; STATUS still well within `handshake_timeout_ms` | |
| 4 | Power-cut the dongle 100× right after CONFIG (relay) | every following session either arms or is refused as "did not start", never a corrupt NVS / crash loop | |

### 1.7 Power-off routes on real hardware (PLAN C18)

Which route reliably cuts the power, and how long the kernel's driver shutdown takes, differs
between machines (drivers that hang in their shutdown handler, firmware that only halts).
Second machine: `python3 host/hwtest/listen.py udp` (or `serial /dev/ttyUSB0`). Test machine
(a test install, unsaved data is lost):
`sudo host/hwtest/poweroff-probe.sh --yes sysrq|syscall [--load] --netconsole <IP of the
second machine>`. 10 runs per variant; per run note the RESULT line and whether the power is
really off (fans/LEDs, power meter at standby watts).

| Machine (model, CPU, disk, kernel, lockdown) | Route | Load | go → "Power down" (median / max) | Power really off (n/n) | Notes |
|---|---|---|---|---|---|
| | sysrq | idle | | | |
| | sysrq | load | | | |
| | syscall | idle | | | |
| | syscall | load | | | |

Then the whole chain with panicord (dongle, `dry_run = false`, `mode = "protect"`): move the
dongle 10×, idle and with `--load`'s writers running by hand; listen.py shows `panicor:
TRIGGER` → `reboot: Power down`. Pass: power off within `power_off_ms` + the measured
"Power down" time every time; `mode = "demo"`: a file written right before the trigger is
intact after the next boot.

## 2. ESP32-C6 fallback (devkit only)

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Pin map in `board.h` against the C6 board | all BNO pins broken out (VERIFY in `board.h`) | |
| 2 | Hardware reset path (C6 keeps the RST GPIO) | reset + session work | |

## 3. Devkit with the eFuse ECDSA key (irreversible: one key block)

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | `enroll --burn-ecdsa-key` (PLAN C0b) | key burnt into KEY0..KEY4 (not KEY5), read-protected, purpose ECDSA_KEY; public key in NVS | 2026-11-28 H2FH4 v0.1: **pass**. KEY0 (BLOCK4), purpose ECDSA_KEY, read- and write-protected; also `ECDSA_FORCE_USE_HARDWARE_K` (docs/hardening.md); boot log `device key in eFuse block 4` |
| 2 | Public-key recovery from two signatures (erase NVS, reboot) | recovered key equals the enrolled one | 2026-11-29: **pass**, same identity 17dbecc1… after erase-flash |
| 3 | TLS 1.3 server signature with the eFuse key | handshakes succeed | 2026-11-28: **pass**, handshakes and dry-run sessions arm (identity, epoch, project CA chain) |
| 4 | 10 000 handshakes / self-tests (H2 ECDSA erratum, PLAN C0) | no wrong signature; check the H2 errata sheet whether TLS signing is affected | |
| 5 | GENKEY again | refused, existing key never replaced | |
| 6 | eFuse budget (`espefuse.py summary`, PLAN C0d) | ECDSA (1) used; Secure Boot digest (1) and flash encryption (1) still free | 2026-11-28: **pass**, only KEY0 used; KEY1–KEY5, Secure Boot, flash encryption, download mode untouched |

## 4. Trust epoch and certificates (PLAN C14, once implemented)

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | COMMIT: EK certificate signed by IK through the hardware ECDSA (`mbedtls_x509write_crt` with the eFuse pk context) | certificate verifies with `openssl verify` against the IK certificate | 2026-11-28: **pass** with `openssl verify -CAfile ca.crt -untrusted IK EK` (dump: `cargo run --example dump_chain`); `-x509_strict` OK since C28 (2026-11-29, key identifiers) |
| 2 | Certificate sizes | IK + EK certificates fit the NVS blob limit and the link frame | 2026-11-28: EK 480 bytes, IK 489 bytes |
| 3 | Chain without project CA (IK self-issued) and with project CA | both arm; wrong name constraint or pathLen is rejected | |
| 4 | Erase NVS, re-provision with the old (public) certificates | host refuses: "device was reset since enrolment" | |
| 5 | Re-enrol | arms again; `enrol_count` incremented | 2026-11-29: **pass**, enrol count 2, no burn (`--burn-ecdsa-key` not given), eFuses unchanged |
| 6 | Unplug, plug into another machine, power up, back | host refuses: boot jump; `reconfirm` accepts | |
| 7 | Host reboot with the stick plugged (USB power kept or cut, depends on the machine) | note boot_count behaviour; tune the policy if +1/+2 is normal | |
| 8 | USB re-enumeration / brownout during a session | note whether boot_count jumps by 2 (false refusals) | |
| 9 | Tamper with the BLOCK3 marker enabled (release-like build) | BLOCK3 written once and write-protected; survives erase-flash; enrol needs `--accept-tampered` | |

### Findings 2026-11-28 (H2 devkit, first eFuse enrolment)

- ~~After the enrolment with the burn the dongle stopped answering~~ Not a firmware hang:
  `espefuse.py summary` (run right after the enrolment) leaves the chip in the ROM download
  mode; reset it afterwards (`--after hard_reset` or unplug). Confirmed 2026-11-29.
- 2026-11-29: a link frame of 5 + 1024 bytes could never be sent over USB-Serial-JTAG (the
  driver ring holds 1024 bytes and takes a write all or nothing); with the key identifiers
  (C28) the TLS certificate record crossed that size and the handshake failed. Fixed in
  `usb_link.c` (chunked writes). The linux interop build cannot show this (pty backend).
- One SENSOR_FAULT (sensor-timeout) during the baseline of the first session after
  `reconfirm`; the next three sessions armed cleanly. Watch whether it recurs.
- Reflashing the app counts as power-ups: the host refused with "powered up outside this
  host" until `panicor-provision reconfirm` (as designed).

### Secure Boot + flash encryption, development mode (PLAN.md C29 step 9, 2026-11-29)

H2 devkit 10:51:DB:60:C4:58, `firmware/tools/secure.sh flash-first dev`:

| # | Test | Result |
|---|---|---|
| 1 | First secure boot burns | `SECURE_BOOT_EN`, KEY1 = `SECURE_BOOT_DIGEST0` (digest `8bc8d501…` of the project key), KEY2 = `XTS_AES_128_KEY` (read-protected), `SPI_BOOT_CRYPT_CNT` = 1, and `DIS_DIRECT_BOOT` (set by the bootloader together with Secure Boot). KEY3–KEY5, JTAG, download mode, SECURE_VERSION unchanged |
| 2 | Signed app boots, re-enrolment into the encrypted NVS | pass: same identity, enrol count 4, STATUS flags `secure-boot,efuse-identity`, dry run arms |
| 3 | Update with an unsigned image | refused after the transfer: image rejected |
| 4 | Update signed with a foreign RSA-3072 key | refused: image rejected |
| 5 | Update signed with the project key | pass: 528 KB in 17 s, rebooted, confirmed, record boot +1, arms |
| 7 | Anti-rollback: signed image with secure version 1, confirmed | SECURE_VERSION 0 -> 1 burnt; a signed version-0 image then refused in UPDATE_BEGIN ("older security version"); dry run arms. Bootloader-side refusal (a version-0 image flashed over USB) not tested |
| 6 | Unconfirmed update (dev layout, before Secure Boot) | rolled back at the next reset (`otadata`: new slot ABORTED, old VALID) |

The update that timed out once (12.7 s) was not a one-off: on 2026-11-29, 3 of 9 updates
stalled at random points (device still running, no reboot, no TLS alert; host trace: the
device simply stopped acknowledging). Cause: a false USB disconnect during flash writes ended
the session (HISTORY.md). Fixed in `usb_link.c`; afterwards 6 of 6 updates in a row.

### Protocol v7 and the frozen update mode (PLAN.md C30b, 2026-11-29)

| # | Test | Result |
|---|---|---|
| 1 | v6 -> v7: image sent with the v6 tool, confirmed with the v7 tool within 60 s | pass; no rollback after 75 s (boot unchanged). Shows why the update mode must be frozen: the old tool alone could not have confirmed the new firmware |
| 2 | Update and confirm through the update mode (HELLO mode 3) | pass: 6 of 6 in a row, 17-18 s each, confirmed with UPDATE_CONFIRM, record boot +1 each |
| 3 | Security report in INFO on the development devkit | not readable on this board (committed: INFO is locked); covered by interop with the firmware's encoder |
| 4 | Bootloader update (C30c) with the project-signed bootloader (48 KB, version 1) | pass: written, read back by the device, rebooted with it, reported version 1, record boot +1 |
| 5 | Bootloader signed with a foreign RSA-3072 key | refused by the device after the transfer ("image rejected"), no reboot, bootloader unchanged |

### ESP-IDF 6.1.1 (PLAN.md C32, 2026-11-30)

| # | Test | Result |
|---|---|---|
| 1 | 6.1.1 bootloader (version 2) over the link, from the 5.5.6 app | pass: the USB boot log shows "ESP-IDF v6.1.1 2nd stage bootloader", the 5.5.6 app boots under it |
| 2 | 6.1.1 app over the update mode, from the 5.5.6 app | pass: confirmed (pending, exact version), record boot +1; `state`: bootloader 2, self-check ok |
| 3 | Existing enrolment after the port | pass: no re-enrolment; the epoch key from NVS (NVS encryption, flash-encryption scheme kept) works in TLS 1.3 |
| 4 | Dry run on 6.1.1 | pass: armed, epoch-key challenges (PSA signatures) answered for 15 s, clean disarm |
| 5 | First attempt | the "6.1.1" images were built by a stale 5.5.6 CMake cache; the device rolled the broken app back by itself (rollback protection worked). `secure.sh build` now starts from an empty directory and checks the ESP-IDF version in both binaries |

### Lockdown of the H2 devkit, variant A with key rotation (PLAN.md C30e, 2026-11-30)

Host `~/.panicor` (release CA "panicor CA nagini-arch-639c59a1", host key 86f62474..., backup key
c819e69c... in `~/.panicor/backup/`). Each burn group confirmed separately.

| # | Step | Result |
|---|---|---|
| 1 | Burn: KEY3 = SECURE_BOOT_DIGEST1 (host key), KEY4 = SECURE_BOOT_DIGEST2 (backup key) | read back equal, write-protected, no new eFuse errors |
| 2 | Bootloader 6.1.1 with three signatures (dev, host, backup) and an app signed with the host key, over the link | both accepted and booted; signature blocks' digests = KEY1/KEY3/KEY4 |
| 3 | Burn: SECURE_BOOT_KEY_REVOKE0 | ROM: "Valid secure boot key blocks: 1 2", boots; a dev-key-signed image is refused ("image rejected") |
| 4 | NVS erase (`esptool erase-region --force`: esptool refuses on a secured chip without it) | unprovisioned, IK kept; INFO security report listed exactly the remaining gaps (first run on hardware) |
| 5 | Burn: CRYPT_CNT 0b111, DIS_DOWNLOAD_MANUAL_ENCRYPT, DIS_PAD_JTAG, DIS_USB_JTAG, SOFT_DIS_JTAG 0b111; write protection of CRYPT_CNT and DIS_ICACHE; DIS_DOWNLOAD_MODE | INFO: "release state yes"; esptool can no longer connect. **Side effect not listed beforehand:** the DIS_ICACHE write protection froze its whole group, among them POWERGLITCH_EN/EN1 (the H2's glitch detector stays off; no firmware switch on the H2) |
| 6 | Enrolment with the release CA (option B: `--ik-public`) | ok; first hardware use of the eFuse key as PSA opaque key (SET_PUBKEY) and of the IK-signed TBS route. The first attempt timed out: the esptool connect test had left the chip stopped in the ROM (download mode refused) until a reset |
| 7 | panicord (dry run) with the release CA | armed without the development warning, clean disarm |
| 8 | Release build (release config, devkit: no tamper marker) | first try: boot not counted (boot counter inside ESP_LOGI, compiled out at warning level - HISTORY.md); not confirmed, **rolled back by the 60 s timer** (first hardware test of that path). Fixed build: confirmed, boot +1, dry run armed |

| 9 | Protocol v8 (C31): normal session host v8 / device v7 | refused (HELLO_ACK mismatch), as designed |
| 10 | v8 release firmware from the v8 host over the frozen update mode | installed and confirmed: the first real cross-version update |
| 11 | Logs to the host | the device's warnings arrive in panicord's log ("device: W (...) update: ..."), no console output |

State afterwards: release firmware 1.0.0 (ESP-IDF 6.1.1), bootloader version 2, Secure Boot with
the `~/.panicor` keys only, flash encryption release, JTAG and ROM download mode off, enrolled
with the release CA. This board stays as it is (experiment); new boards will be ESP32-C5.

### C33 review firmware on the locked devkit (PLAN.md C33, 2026-11-30)

| # | Test | Result |
|---|---|---|
| 1 | Signed release update 5993cef over the frozen update mode (`secure.sh update release`) | confirmed by the device, record boot 4; `state`: secure version 1, bootloader 2, not pending, self-check ok (now proves key and sensor, F8) |
| 2 | First try | refused on the host: the device record was root-owned (written by a root process before the L1/D5 fix); `chown` once, the fixed code keeps the owner |
| 3 | Dry run 20 s with telemetry | armed, ~48 frames/s, Baseline -> Quiet, clean disarm (rc 0); the boot's device logs (pending verify, confirmed) arrived in panicord's log |
| 4 | Second process on the dongle during the run (`panicor-provision state`) | refused (EBUSY, TIOCEXCL), the armed session unaffected |
| 5 | Six arm/disarm cycles, 3 s each (sensor START/STOP handshake with sequence numbers, F3) | all armed, identical frame counts (31 Baseline, 164 Quiet), session 24 -> 29, no sensor error or fault |
| 6 | Idle dry run, 10 min, devkit untouched on the desk | ~30 000 frames, all Quiet after the baseline: no false trigger, no sensor timeout, clean disarm |
| 7 | Motion trigger (devkit moved by hand) | pass: MOTION latched (reasons gyro + accel: 740 mrad/s, 4951 mm/s²) in the first frame after the move, ~8 s after arming; trigger chain ran to "would power off" (dry run), exit code 3 |
| 8 | Security flags from `pc_security.c` (C30 step 3), update d60e76f | confirmed, boot 5; STATUS flags: secure-boot, flash-encryption, jtag-disabled, secure-download, efuse-identity (all release flags under the stricter rules); armed on the release CA without a warning |
| 9 | USB path and challenge round trip (C34 #8), first arming after the change | pinned: `0000:00:14.0/usb1[1d6b:0002]/1-6[303a:1001]` (no hub), round trip 66 ms; later armings: same path, no lag alarm |
| 10 | Protocol v9 firmware 39d7b51 over the frozen update mode | confirmed, boot 6; dry run armed on the v9 host |
| 11 | BNO085 FRS records (C34 #3 spike) | sw 3.2.13 part 10004148 build 6; serial record 0x4B4B **empty**, user record 0x74B4 **empty**: no per-unit factory ID |
| 12 | Switch loop on, IO22 open (nothing wired; firmware 39d7b51, the switch pin later moved to IO11) | MOTION (switch) in the baseline: arming failed, trigger fired (dry run, exit 3) |
| 13 | Protocol v10 firmware d6dcb22, first arming: label written into the BNO085's empty user record | the write landed (next start read it back) but the driver reported ESP_ERR_INVALID_RESPONSE: the real sensor ends the write with a status the first driver did not accept; the host warned, armed, and pinned the label at the next arming (`8ae87387...`) |
| 14 | Firmware bb757f6 (FRS write accepts "record valid", logs the raw status) | confirmed, boot 8; two armings: label as pinned, no warning |
| 15 | Wrong label pinned in the record (test only, restored afterwards) | "sensor label ... instead of the pinned ...: the motion sensor was replaced or reprogrammed": arming failed, trigger fired (dry run, exit 3); with the real label it arms again |

### Test machine (PLAN.md C35, 2026-11-30)

Lenovo ThinkPad 20BWS11H00, Arch, kernel 7.3.6, LUKS root unlocked by a TPM agent, iTCO
watchdog, no IOMMU active, no Thunderbolt. Kit installed with `install-kit.sh` over SSH.

| # | Step | Result |
|---|---|---|
| 1 | Kit install (package, identity, record, udev rule) | ok; `panicord --check`: sysrq o and the power-off syscall available, ACPI S5 |
| 2 | First contact after plugging the dongle in | **silent** (no byte on HELLO, also in update mode); a reset through RTS (esptool's hard-reset pattern) brought it back. Cause open: something toggled DTR/RTS at enumeration and left the chip in the ROM (download mode is off). Watch for it at the next plug-in |
| 3 | `reconfirm` (two power-ups: plug-in, reset) | accepted; USB path pinned on this machine (`usb2/2-3`, no hub), round trip 66 ms, sensor label as pinned |
| 4 | Dry run | armed, ~48 frames/s, quiet |
| 5 | Setup: `init_on_free=1` (UKI rebuilt, the old one kept as `arch-linux-before-panicor.efi`), lid respects the suspend block, `inhibit_suspend`, watchdog `/dev/watchdog0`, reboot | all checks green except memory encryption (none), UEFI MOR, IOMMU (firmware setting); after the reboot the dongle answered at once (boot +1) |
| 6 | Environment measurement (rest, 75 s, laptop on a desk) | magnetometer unchanged at most 60 ms, acceleration 120 ms: `frozen_ms` 600 proposed; field 54-58 uT; not adopted (no allowed-disturbance phase yet) |
| 7 | Power-off route alone: `poweroff-probe.sh --yes sysrq` (idle) | power off; "Stopping disk" 188 ms after the go (kernel log streamed over SSH: the development machine's firewall drops the netconsole) |
| 8 | Real trigger: laptop moved | `panicor: TRIGGER` (motion) -> wipe done 2 ms -> page cache dropped 29 ms -> `sysrq: Power Off` 32 ms -> disk stopped 116 ms; power off |
| 9 | Real trigger: dongle pulled out | triggered by **motion** (pulling moves the sensor) before the USB disconnect; power off 39 ms after TRIGGER |
| 10 | Real trigger: USB unbind in software, dongle at rest | "device disconnected or I/O error"; power off 42 ms after TRIGGER |
| 11 | `kill -9 panicord` while armed | restart triggered "previous panicord ended while armed" **5.1 s** after the kill (RestartSec=5s): fixed, RestartSec=100ms with back-off to 5 s |
| 12 | `panicorctl reboot` while armed | announced, queued, disarmed, no trigger; MOR set; the shutdown hook runs after journald (not in the journal) |
| 13 | **After a warm reboot the dongle is deaf** (it stays powered) | enumerates, takes no data (the host's close waits in `tty_wait_until_sent`); an RTS reset (chip restarts: boot counter rises) and a USB port disable/enable do not help, only a replug. A fresh dongle survives open/close cycles, driver rebind, deauthorize, port reset and 20 s runtime suspend. Reproduced once more on purpose. `usbmon` is blocked by the kernel lockdown. Open: UART console of the devkit for the ROM/app output |
| 14 | Host tools with the deaf dongle | close() hung up to 30 s: fixed (`serial::Tty`: wait while the device takes output, discard after 1 s without progress) |
| 15 | **Cause of the deaf dongle** (diagnosis build a682459, UART0 console on the free TX pin, FTDI on the development machine, GND not connected) | at the host's reboot the dongle saw `E BOD: Brownout detector was triggered`, then `rst:0x1 (POWERON),boot:0x0 (USB_BOOT)`: GPIO9 (BOOT strap) read low at the power-on reset, so the ROM chose USB download mode, refused it (`Download boot modes disabled`, the eFuse) and restarted (`rst:0x3 (LP_SW_HPSYS)`) with the same latched strap value, 3486 times and on. Only a power-on reset samples the straps again: CPU/RTS resets cannot help, a replug does |
| 16 | `systemctl reboot` of the test machine (panicord not running) | **hung** after the shutdown hook: "watchdog0: watchdog did not stop!" (twice), "panicor hook: reboot: final key wipe", "page cache dropped", then nothing; Ctrl-Alt-Del rebooted it. Earlier reboots of this machine came back by themselves |
| 17 | Reboot test repeated with the FTDI's GND connected | same: brownout at +13 s, `POWERON` with `boot:0x0 (USB_BOOT)`, ROM loop (2919 restarts); the reboot itself completed (49 s). The query of the deaf dongle now ends after 2 s ("write stalled") instead of hanging. So the laptop dips VBUS at every warm reboot; the adapter is not the cause |
| 18 | Same with 10 kOhm from GPIO9 to 3V3 soldered onto the devkit | **no effect**: brownout at +13.3 s, `POWERON` with `boot:0x0 (USB_BOOT)`, ROM loop (3265 restarts). Not a slow strap pin: the chip makes its power-on reset during the dip at too low a voltage while EN (RC 10 kOhm / 1 uF, the capacitor stays charged) stays high. Fix: a voltage supervisor on EN (design.py U5, APX803S-29, open-drain) |
| 19 | Firmware option PANICOR_BROWNOUT_SLEEP (brownout interrupt -> deep sleep 500 ms instead of a restart, detector at 2.94 V), GPIO9 resistor still fitted, 4 warm reboots | 4/4 pass: `brownout: deep sleep for 500 ms`; once a power-on reset with the straps read right (`boot:0x8`), three times the deep sleep bridged the dip (`rst:0x5 (SLEEP_WAKEUP)`); no ROM loop, the dongle answered after every reboot (boot 41-44). Now the release default |
| 20 | Same, GPIO9 resistor removed again, 3 warm reboots | 3/3 pass (deep-sleep wake, `boot:0x8`, no ROM loop, the dongle answered: boot 46-48): the deep sleep alone is enough |
| 21 | Shutdown hook with `mlockall` (it hung twice before, between "page cache dropped" and "keys wiped"), 3 warm reboots | no hang (back after 501 s: waited in the initramfs for the disk unlock; 43 s; 123 s); dongle 3/3 (boot 49-51) |
| 22 | Release image 639344a (brownout deep sleep on, no console), 1 warm reboot | pass: `rst:0x5 (SLEEP_WAKEUP)`, `boot:0x8`, no ROM loop, the dongle answered (boot 53) |
| 23 | Lid closed while armed (dry run) | **the lid triggers**: `motion: magnetic` 7 ms before logind's "Lid closed" (the lid magnets change the field at the dongle); the dry run then ended panicord, its block went with it and logind suspended. For real: an immediate power-off; disarm before closing the lid (now in the runbook and in control) |
| 23b | Lid closed **slowly** while armed (dry run, telemetry) | triggers, but only just: over the last 3 s the magnetic change rose steadily from ~1.1 to 10.05 uT (threshold 10 uT, debounce 3 samples); gyro <= 7 mrad/s, accel <= 56 mm/s2, tilt and orientation <= 0.24 deg: the base does not move, only the lid magnet is seen. The margin depends on the port's distance to the lid magnet: not a dependable trigger; the suspend block covers the lid |
| 24 | The same suspend block without panicord (`systemd-inhibit` with panicord's `sleep:handle-suspend-key:handle-hibernate-key:handle-lid-switch`, mode block), lid closed 17 s | **no suspend**: the block holds with LidSwitchIgnoreInhibited=no |
| 25 | Power button while armed (dry run), held for 5 s | coordinated power-off at once ("power button while armed: coordinated power-off", queued, disarmed, no trigger); the controller's hard cut after 4 s never came, the machine was already powering off |
| 26 | Power cut (`sysrq o`) 1 s after ARMED, boot, arm again | arms **without reconfirm**: record session 56 / boot 54, device boot 55 session 57, accepted. The armed marker is in /run: no "ended while armed" trigger after a power cut (by design) |
| 27 | Disk key gone from RAM after a trigger | not testable here (needs a cold-boot rig); covered by the VM RAM measurements (`ramdump-exp.sh`); on this hardware "wipe done" 2 ms after the trigger |
| 28 | C36 package (suspend block default, logind drop-in, sleep hook, held-button trigger), power button held 2 s while armed (dry run) | classified **short**: coordinated power-off ("power button while armed: coordinated power-off", logind "Power key pressed short") |
| 29 | Raw events of the power button (logind blocked), held 2-3 s | `KEY_POWER value=1` and `value=0` **15 us apart**: the ThinkPad's ACPI button reports one event, the hold is invisible to the OS (only the controller sees it and cuts the power after ~4 s). The held-button trigger works only on buttons that report the release for real |
| 30 | Coordinated power-off held up by a service that stops in 90 s, armed for real, power button pressed, sensor moved after ~10 s | **powered off at once** on the movement: panicord stays armed through the coordinated shutdown (user's choice for the power button: coordinated, not an immediate trigger) |
| 31 | Suspend while armed (dry run). `systemctl suspend -i` | refused by systemd 262 itself, also for root: ignoring inhibitors needs a polkit rule |
| 32 | `systemctl start systemd-suspend.service` while armed (dry run; bypasses logind and the block) | the sleep hook reported it (18.581), **trigger at 18.588**, the hook returned at 18.599, `PM: suspend entry` at 18.600: the trigger runs before the suspend (for real the machine is off by then) |
| 33 | C37: `systemctl start ctrl-alt-del.target` while armed (dry run; the kernel's Ctrl-Alt-Del path) | trigger "Ctrl-Alt-Del pressed while armed" 18 ms after the target started; no reboot |
| 34 | C37: power button pressed while armed (dry run), twice | both times the **motion** trigger fired first (`gyro,accel` at the press): the dongle sits in the laptop's port, so pressing the button moves it. The button's own path not reached on this hardware (covered by the VM test C6) |
| 35 | C37: Ctrl-Alt-Del at the keyboard, not armed (panicord ended after the dry-run trigger) | reboot through `panicorctl ctrl-alt-del` |
| 36 | C37: power button pressed gently while armed (dry run), no motion | trigger "power button pressed while armed" at the press (logind: "Power key pressed short", no power-off: the inhibitor held); machine stayed on |












2026-12-05: the locked second C5 devkit (D0:CF:13:E5:12:24, TEE in release storage mode, PLAN.md
C46) moved to the test machine. Package updated to the current build (protocol v12); the host
identity of the development host's `panicor-hw` CA and the device record moved there by hand
(as Maintenance → Import does; the old pairing for 17dbecc1… parked in
`/var/lib/panicor/moved-20261205-104410`, full backup in `/root/panicor-backup-20261205-104349.tar`);
`dry_run = true`, udev rule on the new serial; reconfirm (USB path `1-2`), arming with
attestation, `panicorctl status` all green. Link updates of this dongle run on the test machine
now (its record is there; `panicor-provision` copied to `/home/pix` as a test tool).
Then (user) `dry_run = false`: armed for real, attestation ok.

### ESP32-C5 devkit (PLAN.md C40, 2026-12-03)

ESP32-C5HF4 rev v1.0, 4 MB flash, 48 MHz crystal, USB serial D0:CF:13:E5:D1:28, eFuses
factory-fresh before; wiring as in `docs/sensor-wiring.md` (C5 devkit). Dev CA
`~/.local/share/panicor-hw`, records `records-c5`.

| Step | Result |
|---|---|
| Software key (`devkit-c5` + `swkey`), erase + flash | INFO: Empty, Software; enrolment with the sensor label; dry-run arming, telemetry ~50 Hz, BNO085 sw 3.2.13 |
| eFuse key: `enroll --burn-ecdsa-key` | KEY0 = ECDSA_KEY_P256, read- and write-protected; the exported public key matched the generated one |
| `secure.sh flash-first dev` (Secure Boot v2 RSA + flash encryption dev) | KEY1 SECURE_BOOT_DIGEST0, KEY2 XTS_AES_128_KEY, CRYPT_CNT 1, SECURE_VERSION 1, DIS_DIRECT_BOOT, SPI_DOWNLOAD_MSPI_DIS. **Also write-protected (off): ECC_FORCE_CONST_TIME, SEC_DPA_LEVEL, XTS_DPA_PSEUDO_LEVEL, XTS_DPA_CLK_ENABLE, SECURE_BOOT_SHA384_EN** (shared WR_DIS bit 14, set by ESP-IDF's app start on Secure Boot builds; TODO.md) |
| After the NVS erase | state Key without the host's help (public key from the ECDSA peripheral); re-enrolment kept the identity 92e0ad8cbbed2ef4 |
| Session | TLS 1.3 with the eFuse key, flags secure-boot, efuse-identity; dry-run arming, telemetry |
| Signed update over the link (`secure.sh update dev`) | 9936e18 installed, confirmed, boot 1, self-check ok |

| Motion trigger by hand (dry run, default thresholds) | trigger after moving it (gyro 1784 mrad/s, accel 1415 mm/s²), panicord exit 3; 931 quiet frames before, no false trigger |
| Tamper wire IO4–IO5 pulled while armed (motion limited to a 60° tilt) | SENSOR_FAULT "tamper" → trigger, exit 3; flag kept in NVS (tamper counter 1), the next arming is refused ("device reports tampering") and triggers; no eFuse marker (devkit build) |
| Back to service | wire back, `esptool erase-region --force` of nvs (0x11000, 24 KB) and nvs_keys (0x17000, 4 KB) only (esptool refuses region erases on Secure Boot chips without `--force`), re-enrolment: same identity, tamper 0 |

| Signed app update with brownout sleep (`PANICOR_EXTRA_DEFAULTS=sdkconfig.defaults.brownout`, detector level 4 = 2.92 V per ESP-IDF's estimate; the C5 counts its levels the other way round from the H2) | 1b9fee1 installed and confirmed |
| Bootloader update over the link (`secure.sh update-bootloader dev`, version 2 → 2, signed) | copied, read back, the ROM's Secure Boot check accepted it at the next boot (console: bootloader compiled 23:44:50), boot 2, self-check ok |
| Warm reboots of the test machine (ThinkPad, C35), C5 on its USB, console on the FTDI of the development machine | 4/4 the same: the brownout interrupt fires (`brownout: deep sleep...` starts), then within the same millisecond the chip resets with `rst:0x19 (RTC_PWR_GLITCH)`, `boot:0x3e (SPI_FAST_FLASH_BOOT)`: one reset, straps read right, **no ROM loop**, the app and the mesh check start, the dongle enumerates after every reboot. The deep sleep is never reached on the C5 (the dip falls below the power-glitch reset first); unlike the H2 the C5 needs no deep sleep to survive the dip |
| Same 4 warm reboots, brownout sleep OFF (app 12d2238, ESP-IDF default: detector level 7 = 2.51 V, reset) | 4/4 the dongle came back: each time `rst:0xf (RTC_BOD_SYS)`, `boot:0x3e (SPI_FAST_FLASH_BOOT)`, no ROM loop. Reboot 1 had a second reset 0.45 s into the app (`rst:0x12 (RTC_SWDT_SYS)`, the hardware super watchdog, most likely a second dip; after `ks-ecdsa: device key in eFuse block 4`), so one boot more. **Result: brownout sleep makes no difference on the C5**; both variants count one boot per host reboot (once two) |
| Afterwards on the development machine | `secure.sh update` refused: "boot 10 expected 3" (the warm reboots and replugs counted, as designed); `reconfirm` accepted it. The reason for the extra boots is visible only on the console, not to the host (PLAN.md C41) |

### Second ESP32-C5 devkit: hardening eFuses (PLAN.md C41 c, 2026-12-04)

ESP32-C5HF4 rev v1.0, USB serial D0:CF:13:E5:12:24, eFuses factory-fresh before. Dev CA
`~/.local/share/panicor-hw`, records `records-c5b`; build `secure.sh build dev` with
`PANICOR_EXTRA_DEFAULTS=sdkconfig.defaults.harden-devkit`.

| Step | Result |
|---|---|
| Wiring check (software key) | first `bno08x: reset failed: ESP_ERR_TIMEOUT` (a loose wire on the breakout, fixed); then enrolment, dry-run arming 1.27 s, 50 frames/s. Once after replugging the firmware did not answer the host until a USB reset (console: "ready") — watch whether it recurs |
| Key stage: plain eFuse-key image, `enroll --burn-ecdsa-key` | KEY0 = ECDSA_KEY_P256, read-protected, identity 8e5ce0a7f77de13f |
| `secure.sh flash-first dev`, first boot | bootloader: SECURE_BOOT_EN, KEY1 digest, KEY2 XTS key, CRYPT_CNT 1, XTS_DPA_PSEUDO_LEVEL 3, WR_DIS RD_DIS; ESP-IDF app start: ECC_FORCE_CONST_TIME; firmware (`secfuse`): SEC_DPA_LEVEL 3, XTS_DPA_CLK_ENABLE, **then** WR_DIS bit 14 (all five values set before the lock), bootloader copied to 0x3F0000 and read back, **then** RECOVERY_BOOTLOADER_FLASH_SECTOR 0x3F0 |
| Next boot | BOOTLOADER_ANTI_ROLLBACK_EN (version 0, not raised) |
| Re-enrolment after the flash erase | same identity (public key from the eFuse key), enrol count 2 |
| Dry-run arming | authenticated 0.29 s, armed 1.37 s, 50 frames/s, flags secure-boot, efuse-identity |
| Bootloader update over the link | "writing the recovery bootloader (version 3)", then the primary, "installed (recovery copy too)", rebooted through Secure Boot, boot 1 |

| Recovery bootloader for real: first sector of the primary bootloader erased over USB (`esptool erase-region --force 0x2000 0x1000`) | ROM: "invalid header … PRIMARY - FAIL, Loading RECOVERY Bootloader", Secure Boot verified it, app started; reconfirm, dry-run arming 1.39 s, 50 frames/s; INFO reported bootloader version 0 (read from the broken primary) |
| Repair through a normal bootloader update | recovery slot, then primary written and read back; boots from the primary again |

| C44: app 1.0.0+173 by update | confirmed; the previous image erased in the background (4.6 s) |
| C44: bootloader 4 (anti-rollback version 1) by update | recovery slot, then primary; at the next start the firmware raised BOOTLOADER_ANTI_ROLLBACK_SECURE_VERSION to 1 (read back: 1) |
| Downgrade through the update path | old bootloader 3: refused by the host ("older than the 4 this host installed"); old app (build 0): refused ("older than build 173"); record keeps `firmware_build = 173`, `bootloader_version = 4` |
| Downgrade with USB access: the old, validly signed bootloader 3 written encrypted into the primary (`esptool write-flash --encrypt --force 0x2000`) | ROM: "RSA-PSS secure boot verification succeeded", "Image security version < Programmed in eFuse", "PRIMARY - FAIL", recovery bootloader 4 loaded, app ran |
| Self-heal | first attempt aborted (ESP-IDF's write guard of the bootloader region); the crashing new app was rolled back automatically to 173. Fixed (645ec88): "primary bootloader broken, running the recovery bootloader 4: repairing the primary … repaired"; next start boots from the primary, INFO reports bootloader 4 |
| Old app slot after the update | raw read of ota_1 (64 KB): all 0xFF |

Not tested yet: the release flow (`prepare`, needs chip v1.2+: this devkit is v1.0); the
dongle's own build refusal without the host's check (unit-tested, the host refuses first).

## 5. Release hardening (irreversible: production device)

Follow `docs/hardening.md` "Procedure". Then:

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Boot a signed image | runs; unsigned image refused | |
| 2 | `espefuse.py summary` | Secure Boot v2 (RSA-3072), flash encryption release, JTAG disabled, `DIS_USB_SERIAL_JTAG` **not** burnt, secure download mode | |
| 3 | Secure download mode: `esptool read_flash` | refused | |
| 4 | Secure download mode: erase / write flash (TODO-SEC 1) | note whether possible. With C14 an erase must only cost the trust (test 4.4) | |
| 5 | Secure download mode: burn an eFuse with `espefuse.py` | note whether possible; if yes, only fail-safe effects (markers) | |
| 6 | NVS encryption | NVS partition content not readable | |
| 7 | Anti-rollback (TODO-SEC 7, once enabled) | an older signed image is refused | |

## 6. PCB bring-up (`h2-module-bottom-bno`, after the board review)

| # | Test | Pass criterion | Result |
|---|---|---|---|
| 1 | Before power: VBUS–GND, 3V3–GND, mesh pin 12–13 resistance, mesh to GND | no shorts; mesh a few ohms (≈ 2.4 Ω), isolated from GND | |
| 2 | First power-up on a current-limited port | 3V3 present, LED off, current plausible | |
| 3 | Flash over the USB plug; ROM download mode via TP1 (IO9) if needed | works | |
| 4 | BNO085 on the bottom: SPI, interrupts, 32 kHz crystal | product ID; reports at the configured rate | |
| 5 | NRST on the EN net | ESP32 reset (EN low) also resets the BNO085; software reset works | |
| 6 | Mesh check on the board | intact at boot; cutting a mesh test coupon (if added) or scratching a test board detects it | |
| 7 | Capacitance of the mesh line (input for TODO-SEC 3) | measure rise time through the internal pull-up; note value and spread between boards | |
| 8 | USB plug orientation and fit | contact side matches a host port | |
| 9 | Thermal/current at 100 Hz with TLS | within USB limits; LDO not hot | |
| 10 | Potting trial (scrap board) | mesh still intact after potting; potted board works | |

## 7. Results

Record date, board, firmware commit and findings here, and move confirmed facts into the
docs (removing the VERIFY note).
