# Physical attack surface

Review of 2026-11-30 (C33), read-only, against the code at that date. **F** = fact from the
code or docs named, **A** = assumption, to be measured on the devkit.

Correction to earlier notes: the link timeout defaults to **300 ms** (`config.rs`,
`panicor.example.toml`), not 120 ms. A USB disconnect does not wait for it: EOF/EIO
triggers at once.

## Summary, ranked by practicality × impact

| # | Vector | Status | Decided by |
|---|---|---|---|
| 1 | Hard power cut (plug, 4 s power-button press, battery), then cold boot | **not covered** (warnings only) | `checks.rs` (SME/TME, MOR warnings); the trigger never runs |
| 2 | Lid close / suspend, then carry the machine off with keys in RAM | covered since C36 (2026-11-30) | `inhibit_suspend = true` by default, the package makes the lid respect the block, a suspend that ignores it triggers (systemd-sleep hook) |
| 3 | Offline dongle surgery: BNO085 replaced by an emulator, mesh ends bridged | **not covered** (TODO-SEC 2, 3) | mesh on In2.Cu only; `tamper.c` checks digital continuity |
| 4 | Magnet placed before arming saturates the magnetometer: the mag check is blind, slow translation passes | **not covered** | `pc_detect.c` compares against the baseline only, no range/saturation check |
| 5 | Opening the case / clamping without moving the chassis (DIMM pull, probes) | **not covered** | the dongle senses chassis motion only |
| 6 | Person at the keyboard or ports: SysRq B, unlocked session, HID or Thunderbolt DMA | partial (warnings) | `checks.rs` sysrq warning; no hotplug trigger, no IOMMU check |
| 7 | Secure Boot fault injection → code execution → IK oracle + EK = perfect clone | not covered (out of scope); the C5 bootloader enables its glitch reset, no eFuse for it (`docs/c5-release.md`) | `hardware-tests.md` C30e row 5 (former H2) |
| 8 | Relay / USB extender in place before arming; delays the trigger up to ~7 s | partial | `Tracker::check`: seq and monotonic uptime only, no device time vs. host time |
| 9 | Fault injection on the running dongle that zeroes a threshold (0 = off) | partial (any crash triggers) | `pc_detect.c` `c->x && …` |
| 10 | Smooth/slow motion, turntable, vibration | mostly covered (mag check); residual: gyro auto-calibration (A) | `pc_detect.c`, defaults in `config.rs` |
| 11 | Cold or heat on the IMU | fail-safe, except a "stuck output" case (A) | no noise-plausibility check |
| 12 | Enrolment in a hostile setting (trust on first use) | inherent; procedural | `hardening.md` |
| 13 | Human factors: `reconfirm` habit, unnoticed failed arming, signing key on the host | partial | `record.rs` BootJump, TODO-SEC 6 |
| — | Unplug/replug, inline inject/modify/replay, clone without fault injection, flash readout, brownout, magnet brought near while armed, daemon kill | **covered** (fail closed) | see below |

## Details

**Magnets (4, 10).** F: the magnetic check is `|mag_raw − base_mag| > mag_delta_cut` (10 µT)
on MAG_UNCAL, absolute against the baseline, so ramping a magnet in slowly while armed still
triggers; saturating it while armed triggers too. F: no plausibility check at the baseline: a
field already saturated or constant when arming leaves the check blind. Translation at
constant velocity then has zero linear acceleration. A: BNO085 range about ±1300 µT; a
neodymium magnet a few cm away saturates it; laptop speaker/hinge magnets near the port may
come close without any attacker. A: with a blind magnetometer, the BNO085's dynamic gyro
calibration could absorb very slow rotations (verify). MEMS accel/gyro have no relevant
magnetic sensitivity; nothing Hall-sensitive on the PCB.

**USB man-in-the-middle (8, 12).** F: TLS 1.3 with pinned IK and EK, the device pinning the
host, AEAD and seq+1: injection, modification, replay and reordering are ruled out; inserting
a relay into a live session is a disconnect (EOF → trigger). A relay present since arming
can forward unchanged while the machine moves away from a still dongle (USB-over-IP,
wireless extender; CONCEPT §2 accepts this as an operating rule), and it can delay frames: the
host compares neither `uptime_ms` with its own clock nor the frame rate, so a backlog builds
until the challenge deadline, about `challenge_interval + challenge_timeout` = 7 s. Frames
are fixed-size ciphertext, motion frames cannot be dropped selectively: the trigger comes,
late. The challenge proves the EK is live, it is not a distance bound. Enrolment is TOFU: the
INFO release report is self-reported; a fake device present at enrolment would be pinned. The
CA is secondary: the host pins IK and EK directly, a stolen CA key alone admits nothing.

**Dongle hardware (3, 7, 9).** F: one mesh line on In2.Cu, checked every 200 ms; the BNO085
and its B.Cu traces are under potting only. Grinding the potting and overdriving MISO with an
emulator does not touch the mesh; bridging the lead vias (0.8 mm apart) defeats it. F: boot
count +1 per session is allowed: a dongle unplugged while disarmed, modified unpowered and
plugged back in looks like a host reboot. F: flash is in-package and XTS-encrypted; an old NVS
image is caught by `session_count`; the eFuse tamper marker survives erases. A: voltage/EM
fault injection on Secure Boot is published for ESP32-V1/C3/C6, the C5 is unstudied; success
means a clone that cannot be told apart. On a running dongle any crash is a reboot → trigger;
a clean instruction skip that zeroes `s_cfg` would silently disable a check.

**Host side (1, 2, 5, 6).** F: the trigger needs a running host. Pull the plug / long-press
the power button (EC-handled) / remove the battery → off with keys in RAM; only SME/TME
prevents a cold-boot read. MOR is set in the shutdown hook and `panicorctl reboot`, **not at
arming**. Suspend is not blocked by default. No udev/hotplug trigger; DMA protection depends on
the IOMMU, which `--check` does not inspect; `kernel.sysrq=438` allows Alt+SysRq+B (warned).

**Covered.** Unplug/replug (EOF/EIO at once, the dongle reboots, the session is gone); a
clone without fault injection (die-bound eFuse key); VBUS sag (reboot → link loss); daemon
kill (armed marker, OOMScoreAdjust, optional watchdog); the power button and
Ctrl-Alt-Del (trigger while armed, C37).

## Countermeasures

Effort: S = hours, M = days, L = hardware revision.

1. **Host, S:** SME/TME (or an explicit `accept_no_memory_encryption`) as a precondition for
   arming; set UEFI MOR when arming, clear it on a clean disarm; recommend `init_on_free=1`.
   The only lever against row 1.
2. **Host, S:** `inhibit_suspend = true` by default; `PrepareForSleep` while armed = trigger.
3. **Firmware, S:** at the end of the baseline refuse arming on a saturated/out-of-range
   magnetometer (`|B|` outside ~15–150 µT, to tune), too little noise (stuck output) or low
   rotation-vector accuracy; while armed, saturation is a fault reason.
4. **Host, S:** bound the lag: `uptime_ms` delta against `CLOCK_BOOTTIME` within ~2 % + one
   frame period, frame rate = `frame_rate_hz`; tighten `challenge_timeout` to ~200–300 ms
   (measure the C5 signing time first; the challenge round trip on the C5 devkit: 29 ms). Optionally pin challenge RTT and USB topology at
   enrolment.
5. **Host, S:** host `boot_id` in the device record: boot +1 without a host reboot/suspend
   means the dongle was re-plugged → refuse or loud `reconfirm`. Closes the unpowered-swap gap.
6. **Host + firmware, S:** host-side check of the per-frame `*_max` values against its own
   thresholds; complemented copy of `s_cfg` verified per sample; no zero thresholds in release
   builds.
7. **Host, M:** hotplug trigger while armed (USB, Thunderbolt, PCI); IOMMU/Thunderbolt
   security level in `--check`; refuse arming with risky `kernel.sysrq` bits; chassis
   intrusion (`hwmon intrusion*_alarm`) as a trigger reason on desktops.
8. **PCB, M–L:** second mesh on B.Cu around the BNO085 and its vias; lead vias apart or
   buried; RC timing on the line (TODO-SEC 3); BNO FRS fingerprint + product ID pinned at
   enrolment (TODO-SEC 2); opaque hard potting, photographed seals.
9. **SoC, L:** a part whose glitch detector can be enabled before write protection (C5); list
   every eFuse write-protect group before burning.
10. **Procedural:** dongle in personal custody when disarmed; enrol only in a trusted setting,
    directly in the machine's port; Secure Boot signing key offline like `ca.key`; every
    `reconfirm` is an incident; loud notification on failed arming, distinct LED for "armed".

Assumptions to measure on the devkit: magnetometer range and gyro auto-calibration, C5 fault
injection feasibility, case-opening accelerations, DRAM remanence, C5 signing time.
