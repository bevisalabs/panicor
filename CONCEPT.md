# panicor — concept

Status: concept, nothing implemented yet. This document is the brief for the implementation.
Items marked **OPEN** are undecided; do not silently decide them, ask the user.
Items marked **VERIFY** are stated from memory and must be checked against current docs before relying on them.

## 1. Purpose

A small hardware device with a motion sensor is attached to a Linux computer. A daemon on the
computer hard-shuts the machine down (e.g. via `/proc/sysrq-trigger`) when the device reports
movement, or when the device can no longer be heard from or trusted.

The device is a compact dongle that plugs directly into a USB-A port of the computer (no
cable), so it moves with the machine. "The computer is being moved" is the trigger, and pulling
the dongle out is a link loss, which is also a trigger. Only USB-A is supported for now.

## 2. Security goal

The one property everything else serves:

> While armed, an attacker must not be able to make the host believe "all quiet" when it is not.

Consequences:

- **Fail closed.** Any state the host cannot positively verify as "genuine device, connected,
  quiet" counts as a trigger: link loss, timeout, authentication failure, malformed data,
  sequence gap, USB disconnect.
- A communication channel cannot be made uninterruptible. Interruption is therefore not
  prevented but turned into a trigger.
- Forged "trigger" messages are not a concern: an attacker who can inject them can also just
  pull the cable, with the same result.
- Confidentiality of the sensor data is secondary; authenticity, freshness and liveness are
  what matter.

### Attacks that must be defeated

| Attack | Countermeasure |
|---|---|
| Replace the device with a dummy that sends "quiet" | Device-unique private key in hardware key storage; host pins the device identity |
| Record quiet traffic and replay it | Fresh session keys per handshake, sequence numbers inside an AEAD channel |
| Man-in-the-middle on the cable | Mutual authentication, both identities pinned |
| Cut, jam or stall the link | Heartbeat timeout on the host triggers |
| Reflash the device with firmware that always reports quiet | Secure Boot v2, flash encryption, debug interfaces disabled |
| Extract the key to build a clone | Key generated in and never leaving the secure element |
| Kill or stop the host daemon | Needs root, largely out of scope; optional hardware watchdog (section 6) |

### Explicitly out of scope / residual risk

- An attacker with root on the host.
- Injecting fake sensor values on the I2C/SPI lines between IMU and SoC after opening the
  device. Mitigation is physical only (single PCB, potting, tamper switch).
- Putting a USB extension between dongle and port without interrupting the link is not
  possible (unplugging triggers), but a dongle that was plugged into an extension or hub from
  the start can be left lying still while the computer is carried away. Operational rule: plug
  directly into the machine.
- Lab-grade fault injection or side-channel attacks on the SoC.

## 3. Hardware

- **SoC:** ESP32-S3 (native USB, Secure Boot v2, flash encryption, eFuse key storage).
- **IMU:** 9-axis. Candidates: BNO085 (on-chip fusion; prefer SPI, I2C is reportedly fragile on
  ESP32, **VERIFY**), ICM-20948, or BMI270 + BMM150.
- **Key storage:** ATECC608B secure element on I2C (P-256, key generated on-chip,
  non-exportable). Fallback without an extra chip: the ESP32-S3 Digital Signature peripheral.
- **Development setup:** ESP32-S3 devkit + IMU breakout + ATECC608B breakout. Firmware
  development starts on this and does not wait for the custom board.

No ESP32 has an IMU in the chip itself; "integrated" means one board.

### Custom board (KiCad)

The final device is a custom PCB in USB-stick form factor, delivered as a KiCad project
(schematic and layout) in `hardware/`.

The user assembles the board by hand, so package choice is driven by solderability. Prefer
leaded or castellated packages and 0603 passives. All package details below are **VERIFY**.

- **Connector:** SMD USB-A male plug. (A PCB-edge plug needs a non-standard board thickness;
  **VERIFY** before considering it.) USB 2.0 full speed only.
- **SoC: ESP32-S3-WROOM-1** (about 18 × 25.5 mm, castellated edges, solderable with an iron).
  Decided for the first revision; it sets the stick width to about 18 mm. Choose a variant
  with the PCB antenna only if no smaller one exists; the radio is not used.
  - Later size reduction, not now: ESP32-S3-MINI-1 (about 15.4 × 20.5 mm, pads underneath),
    or the bare chip with in-package flash (QFN56, 0.4 mm pitch) plus crystal.
- **IMU options.** Every current MEMS IMU is a leadless package, so this is the one part that
  needs solder paste and hot air or a hotplate (which is also gentler on MEMS parts than an
  iron), or assembly by the PCB manufacturer.
  - BNO085 (LGA-28, 0.5 mm pitch): 9-axis in one part with on-chip fusion, runs at 3.3 V.
    Preferred.
  - LSM6DSO-family 6-axis + LIS3MDL magnetometer (two small LGAs): simple and widely available,
    fusion in firmware.
  - BMI270 + BMM150: the BMM150 is a wafer-level package, very hard by hand.
  - ICM-20948 (QFN-24, 0.4 mm pitch): its I/O supply is 1.8 V, which adds a regulator and
    level shifting. Not recommended.
  - Fallback if no hot air is available: a small IMU breakout soldered on as a daughterboard,
    at the cost of size.
- **Secure element:** ATECC608B in SOIC-8, easy with an iron.
- **Power:** 5 V from VBUS, 3.3 V LDO in SOT-23-5, decoupling per datasheets.
- **USB:** ESD protection on D+/D- (e.g. a SOT-23-6 array).
- IMU and secure element placed close to the SoC with short inner traces.
- The IMU driver sits behind a small sensor interface in the firmware so the part can change
  without touching detection or protocol code.
- **Service access:** boot and reset as test pads only, no buttons; one status LED.
- **Optional:** tamper switch input, footprint for potting/enclosure.
- Keep pin assignments identical between devkit wiring and the custom board where possible,
  and collect them in one firmware header.

Process: schematic first, ERC clean (`kicad-cli`), then layout with DRC clean. Generated KiCad
files must be reviewed by the user before anything is sent to fabrication; say so explicitly
when delivering them.

## 4. Secure channel

Transport is USB CDC-ACM (TinyUSB on the S3's native USB). All security is at the application
layer, so the transport could later be swapped.

- **Protocol:** TLS 1.3 with mutual authentication, run over the serial byte stream (mbedTLS
  with custom BIO callbacks on the device). Device is the TLS server, host daemon the client.
  - **VERIFY:** TLS 1.3 support in the current ESP-IDF mbedTLS together with ATECC608-backed
    ECDSA via `esp-cryptoauthlib`. Fallback: TLS 1.2 restricted to
    ECDHE-ECDSA with AES-256-GCM.
- **Device identity:** ECDSA P-256 key in the secure element, certificate signed by a
  project-local CA created at provisioning. The host pins the CA and the device certificate
  fingerprint.
- **Host identity:** client certificate from the same CA; the device stores the pinned
  fingerprint. Key in a file (root-only) at first, in the host's TPM 2.0 as a later milestone.
- **Key-store abstraction on the device** with three backends behind one interface:
  software key (development only), ATECC608B, DS peripheral.

### Application messages (inside TLS)

Fixed-size binary frames, little-endian:

| Field | Size | Notes |
|---|---|---|
| type | 1 | `HEARTBEAT`, `TRIGGER`, `STATUS`, host→device `CONFIG` |
| seq | 4 | Strictly +1 per frame; any gap is a trigger on the host |
| uptime_ms | 4 | Device monotonic clock |
| state | 1 | quiet / moving / sensor fault |
| payload | fixed | Raw accel, gyro, mag samples (for logging and threshold tuning) |

- Device sends at a fixed rate (start with 50 Hz, configurable).
- Host triggers if no valid frame arrives within the timeout (start with 300 ms, configurable).
- A sensor fault on the device is reported as such and treated as a trigger while armed.

## 5. Motion detection

- Detection runs on the device, which sends `TRIGGER`. The host additionally sees raw samples,
  so thresholds can be tuned and a host-side check can be added later.
- First algorithm: on arming, capture a baseline; trigger when gyro rate or deviation of the
  acceleration vector from baseline exceeds a threshold for N consecutive samples.
- All thresholds are user-configurable in the host configuration file (gyro rate, acceleration
  deviation, debounce sample count, frame rate, heartbeat timeout). The host pushes them to
  the device with `CONFIG` during arming; the device acknowledges the values in `STATUS` and
  the host refuses to arm on a mismatch.
- Ship conservative defaults; good values need measurement on real hardware (desk bumps,
  typing vibration, fans). Build a log/plot mode on the host for this.

## 6. Host daemon (Linux)

- **Language: Rust.** Reasons: no runtime or garbage collector in a process with a hard
  timing path and locked memory, rustls runs over any `Read + Write` (so directly over the
  serial device), and a TPM-backed client key can be plugged in later as a custom signer.
- Runs as root, `mlockall`, typically as a systemd service.
- **Arming is starting the process; disarming is stopping it.** There is no separate control
  interface.
  - Start: `ARMING` (open device, handshake, push config, capture baseline) → `ARMED`.
  - If arming fails (no device, authentication failure, config mismatch), the process exits
    non-zero **without** triggering, and says clearly that the machine is not protected.
  - In `ARMED`, there is no reconnect grace period: session loss is a trigger.
  - A clean stop (SIGTERM/SIGINT from root) disarms. Any other way the process dies leaves the
    machine unprotected unless the optional watchdog is used; document this.
  - A stop that is part of a system shutdown or reboot is not a disarm: systemd sends the same
    SIGTERM then, also for reboots started without root (Ctrl-Alt-Del, reboot key, greeter).
    While armed, the daemon asks systemd (`systemctl is-system-running` reports `stopping`) and
    triggers instead; if it cannot tell, it triggers as well. Disarm before a planned reboot.
- **Suspend/resume:** while the machine sleeps the daemon does not run, so it is unprotected,
  and on resume the link has usually dropped, which triggers a shutdown.
  - Always: print a warning about this at startup and document it.
  - Optional (`inhibit_suspend`, off by default): hold a systemd-logind inhibitor lock for
    sleep and lid-switch handling while armed, so suspend is blocked. Privileged users can
    override such locks; mention that in the docs. **VERIFY** the logind inhibitor semantics.
  - Without the option, take a delay lock where possible to log a clear message before the
    machine sleeps.
- **Trigger action:** get secrets out of RAM as fast as possible, then power the whole machine
  off. Power off, not reboot: a reboot keeps the RAM powered.

  The action is a fixed sequence under a hard deadline. Everything it needs (file descriptors,
  device handles, buffers) is prepared at arming time, so the trigger path does no allocation,
  path lookup or disk access.

  1. **Wipe disk-encryption keys from kernel memory** (optional stage, on by default when
     dm-crypt volumes are configured). These are the most valuable secrets and wiping them
     takes milliseconds, unlike overwriting all RAM. Mechanism: suspend the dm-crypt device
     without flushing, then send it the `key wipe` message; `cryptsetup luksSuspend` is the
     slower, higher-level equivalent. **VERIFY** the exact device-mapper calls and that they
     cannot block. Never use `luksErase`: that destroys the on-disk key slots permanently.
  2. **Immediate power off** without sync or unmount: the `reboot(2)` syscall with
     `LINUX_REBOOT_CMD_POWER_OFF`, with writing `o` to a pre-opened `/proc/sysrq-trigger` as
     fallback.

  A watchdog thread started at the same instant executes stage 2 unconditionally after a short
  deadline (configurable, default around 100 ms), so a hanging stage 1 can never prevent the
  power off.

  Overwriting all RAM before power off is deliberately not part of the sequence: at realistic
  memory speeds it takes seconds for tens of gigabytes, which is longer than just cutting
  power. Clearing "all RAM" fast is instead a matter of machine setup, which the daemon checks
  at startup and reports as warnings when missing (**VERIFY** each):

  - **Memory encryption** (Intel TME, AMD SME via `mem_encrypt=on`): RAM is encrypted with a
    key that lives only in the CPU and is gone at power off. This is the fastest possible
    "wipe" and the recommended setup where the hardware supports it.
  - **`init_on_free=1`** kernel parameter: freed memory is zeroed continuously, so less stale
    data is lying around at trigger time.
  - **Memory Overwrite Request** (TCG MOR, UEFI): firmware wipes RAM on the next boot, which
    covers an attacker who powers the machine back on to dump memory.

  Keep the action pluggable behind a small interface so further stages can be added.
- **Dry-run mode** that logs instead of shutting down. This must be the default until the user
  explicitly switches it off, in config and in all tests.
- **Optional:** feed `/dev/watchdog` so a killed or frozen daemon leads to a reset.

## 7. Firmware

- ESP-IDF (C). It has the best support for Secure Boot, flash encryption, mbedTLS and
  `esp-cryptoauthlib`.
- Tasks: sensor sampling, detection, TLS session, USB CDC.
- If the TLS session drops, the device simply waits for a new handshake; all policy is on the
  host.

### Hardening (production only)

- Secure Boot v2, flash encryption in release mode.
- Disable JTAG and USB-Serial-JTAG, disable or restrict ROM download mode.
- **eFuse burns are irreversible.** Develop with all of this off and the software key backend.
  Never burn eFuses or lock a secure-element configuration zone without explicit confirmation
  from the user for that specific step.

## 8. Provisioning tool

Host-side CLI that:

1. Creates the project CA (once) and the host client certificate.
2. Asks the device to generate its key, fetches the public key, issues the device certificate.
3. Writes the device certificate and the pinned host fingerprint to the device.
4. Writes the pinned device fingerprint into the daemon configuration.

Provisioning is only possible before the device is locked.

## 9. Suggested repository layout

```
firmware/     ESP-IDF project (C)
host/         daemon (Rust)
provision/    provisioning tool (Rust, shares protocol/crypto crates with host/)
hardware/     KiCad project for the USB-A dongle
docs/         protocol and threat-model details as they firm up
```

## 10. Milestones

1. Firmware reads the IMU and streams plain frames over USB CDC; host tool logs and plots them.
2. Frame protocol, heartbeat, timeout and state machine on the host, in dry-run mode.
3. TLS with mutual authentication using the software key backend; provisioning tool.
4. ATECC608B backend; key generated on-chip.
5. Motion detection with configurable thresholds, tuned on real data.
6. Real trigger action, behind an explicit config switch.
7. KiCad project for the USB-A dongle: schematic, then layout. Can run in parallel with 2–6
   once the IMU and SoC package are fixed.
8. Production hardening (Secure Boot, flash encryption, interface lockdown), on a sacrificial
   board first.
9. Optional: host key in TPM 2.0, watchdog, tamper switch.

## 11. Decisions

Decided:

- Form factor: dongle plugged directly into USB-A; movement of the machine or removal triggers.
- Custom PCB, delivered as a KiCad project.
- Arming by starting the host process, disarming by stopping it.
- Host software in Rust.
- Thresholds configurable in the host configuration.
- Trigger condition: a configured threshold is exceeded (plus the fail-closed cases in
  section 2).
- Suspend/resume: warn always, optionally block suspend while armed.
- Board is hand-assembled by the user.
- SoC package: ESP32-S3-WROOM-1 for the first revision, smaller later.
- Trigger action: wipe disk-encryption keys, then immediate power off, under a hard deadline.

- IMU: BNO085.
