# Security TODO

Open attack paths from the review of 2026-11-26 (after C11/C12, branch `h2-module-bottom-bno`).
Ordered as found; the suggested priority is at the end. Status: open / planned / done.
Each item gets an entry in `HISTORY.md` when it is fixed.

## 1. Tamper flag and provisioning lock only in NVS — done (PLAN C14, protocol v4)

**Attack.** Both the tamper flag (`store_set_tampered`) and the "committed" lock live in NVS.
If the ROM's secure download mode still allows flash write/erase (expected from the ESP-IDF
docs, VERIFY on the devkit), an attacker holds TP1 (IO9) low while plugging in, erases the
NVS region and provisions the device again with public data: the original device
certificate and the host certificate fingerprint (both on the host). The eFuse key is
unchanged, so the identity matches; the tamper flag is gone.

**Fix.**
- Burn "committed" and "tampered" as eFuse bits (user block BLOCK3), never resettable. A
  committed device without its NVS data refuses to work instead of accepting provisioning.
- Remove the IO9 test pad from the production board, or burn `DIS_DOWNLOAD_MODE` (then no
  firmware update over USB at all).

**Chosen design (PLAN C14, 2026-11-26):** a reset is allowed but destroys the trust. Epoch key
EK generated at COMMIT (only in encrypted NVS) is the TLS key; the eFuse identity key IK
signs its certificate (IK certificate = constrained sub-CA, pathLen 0). The host pins IK
(identity) and EK (epoch), follows boot/session/tamper counters (boot jump = refuse) and
counts re-enrolments; a one-time BLOCK3 eFuse marker keeps tamper evidence across resets.
With that, the eFuse bits for "committed" and removing the IO9 pad are no longer needed.

## 2. The mesh does not see a BNO085 swap — open

**Attack.** The mesh is on In2.Cu. The BNO085 and its bus traces between the pads and the
vias (1–6 mm on B.Cu) are on the surface. Grinding the potting on the bottom, desoldering the
BNO085 and wiring an emulator to its pads does not touch the mesh; after power-up the
firmware talks to the emulator.

**Fix.**
- A second mesh ring on B.Cu around and between the BNO085 parts (tears when hard potting is
  removed there).
- Sensor plausibility (PLAN C10 f): product ID and firmware version pinned at provisioning,
  real noise present, magnetic field magnitude in the geomagnetic range.
- Sensor fingerprint: hash of the BNO085's factory calibration FRS records (unit specific),
  stored at provisioning and compared at every session. Raises the effort for an emulator;
  not an authentication.

## 3. Mesh bypass by bridging its two ends — open

**Attack.** The lead vias (64.0/54.0 and 64.0/54.8) are 0.8 mm apart and reachable from the
bottom. A bridge between them carries the random pattern correctly; then the mesh can be cut
anywhere.

**Fix.** Capacitance check: charge the line through the internal pull-up and time the rise
(about 45 kΩ × 30 pF ≈ 1.4 µs, measurable with a timer). Cut-off mesh segments change it
even with bridged ends. Reference value stored at provisioning.

## 4. Slow translation below the thresholds — done (PLAN C13, protocol v3)

**Attack.** Gyro, tilt and orientation only see rotation; translation is seen only through
linear acceleration (default 400 mm/s² with debounce). Sliding the laptop smoothly without
rotating it can stay below.

**Fix.** A threshold on the magnetic field vector against the baseline: indoors the field
changes over a few decimetres (steel, cables). Fifth threshold in CONFIG, new reason bit.
Done: `mag_delta_cut` (default 10 µT) on the uncalibrated field, reason bit 8 `magnetic`.
Still to measure on the devkit: noise of the field delta and the false-trigger rate.

## 5. Host: the daemon dies quietly — done (PLAN C13)

**Attack.** If `panicord` dies without running its trigger path (OOM killer, crash, SIGKILL)
or is frozen (SIGSTOP), nothing powers off. systemd restarts it after 2 s and it arms again
with a new baseline at the new place.

**Fix.**
- `OOMScoreAdjust=-1000` in the unit.
- Armed marker in `/run/panicor`: a new instance that finds it triggers instead of arming.
- Hardware watchdog (`/dev/watchdog*`), opened while armed and fed by the monitor thread;
  magic close on a clean disarm. Covers crash and freeze.

Done: all three (`guard.rs`, `system.state_dir`, `system.watchdog`). Remaining gap: without
the watchdog, nothing watches during the 2 s until the restart, and a watchdog reset does
not wipe the dm-crypt key.

## 6. Host: other ways around the trigger — partly done

- Suspend: optional logind inhibitor exists (`system.inhibit_suspend`, `inhibit.rs`);
  privileged users can override it. Consider making it the default, or treating a suspend
  request as a trigger.
- DMA / hotplug (Thunderbolt, PCIe, USB) attacks on the running machine: optional trigger on
  new devices while armed (udev); recommend IOMMU / kernel DMA protection in the docs.
- Cold boot after power-off: the dm-crypt key is wiped first (`dmcrypt.rs`); other RAM
  secrets survive for seconds to minutes. Recommend memory encryption (AMD SME / Intel TME)
  and `init_on_free=1`.
- A failed arming leaves the machine unprotected: needs a loud notification, not only a log
  line.

## 7. Firmware rollback — done (PLAN C29, 2026-11-29)

**Attack.** Secure Boot accepts every image signed with our key, including old versions
with known bugs.

**Fix.** `CONFIG_BOOTLOADER_APP_ANTI_ROLLBACK` with the secure-version eFuse.

**Done.** Secure configurations enable it; the device also refuses an older image in
UPDATE_BEGIN. Verified on the former ESP32-H2 devkit: SECURE_VERSION 0 -> 1, a version-0 image
refused; the C5 devkit runs with SECURE_VERSION 1 (hardware-tests.md).

## Accepted / out of scope

- Fault injection (glitching) against Secure Boot: published for other ESP32 variants,
  unknown for the C5 (its bootloader enables the glitch reset; no eFuse for it). Potting raises
  the effort.
- Side channels on the ECDSA peripheral: lab-grade.
- Acoustic or magnetic interference with the MEMS: at most a false trigger (denial of
  service, fails safe).
- Root on the host. Keep the CA key and the firmware signing key offline.

## Priority

1 (eFuse bits, IO9 pad) → 5 (watchdog, OOM) → 2 → 3 and 4 → 6 and 7.
Started 2026-11-26: 4 and 5.
