# Motion sensor: options

Status (2026-12-04, user decision): **option A stays** (BNO085). Option B is recorded for a later
decision; nothing is switched. Numbers from the official datasheets: CEVA BNO08X 1000-3927
v1.17 (raw sensors by reference to Bosch BMF055 BST-BMF055-DS000-04 rev 0.4), Bosch BMI323
BST-BMI323-DS000-13 rev 1.7, BMM350 BST-BMM350-DS002-29 rev 1.29, BMA400 BST-BMA400-DS000-14
rev 2.3, ST LIS2DW12 DS11811 rev 9. Noise at 100 Hz sampling (~50 Hz bandwidth, per axis);
"margin" = default threshold / noise or error.

## Option A: BNO085 (current)

9-axis sensor with CEVA's fusion firmware on its own microcontroller; the firmware uses its
fused reports (linear acceleration, gravity, rotation vector, calibrated gyro and
magnetometer). Protected by the pinned sensor label, the tamper mesh around the bus, and the
host's plausibility checks.

Weak points:
- closed third-party firmware in the measuring chain;
- one sensor: whoever controls its bus or replaces it controls what the dongle "feels";
- no self-test (none documented), so no physical liveness check;
- the fused outputs' accuracy is close to the default thresholds:

| Default threshold | BNO085 accuracy (datasheet, simulated) | Margin |
|---|---|---|
| Linear acceleration 0.041 g (400 mm/s²) | 0.036 g | 1.1 |
| Tilt 3° | 1.5° (gravity, static) | 2 |
| Orientation 10° | 2–3.5° (CEVA: "typically 5°" in practice) | 2.9 |
| Rotation 8.6 °/s (150 mrad/s) | 3.1 °/s | 2.8 |
| Field change 10 µT | 1.4 µT | 7 |

(Absolute errors; against a baseline taken at arming they are pessimistic.)

## Option B: Bosch raw sensors + an independent second accelerometer

| Part | Role | Key data |
|---|---|---|
| Bosch BMI323 (accel + gyro, LGA-14 2.5 × 3 mm, SPI) | main motion sensor | accel 1.6 mg rms (16-bit), gyro 0.06 °/s rms, offset drift 0.3 mg/K and 0.04 °/s/K, self-test of accel and gyro on command (100–350 ms), ~0.7 mA |
| Bosch BMM350 (magnetometer, WLCSP 1.28 × 1.28 mm) | heading, slide without rotation | 0.19 µT (x,y) / 0.45 µT (z) rms, 0.1 µT resolution, 0.2 µT/K; **I2C/I3C only, VDD 1.72–1.98 V** |
| ST LIS2DW12 (LGA-12 2 × 2 mm, SPI) — or Bosch BMA400 | independent cross-check, battery-mode wake-up | 0.8 mg rms (high-performance), 0.2 mg/K, electrostatic self-test, µA-class low-power modes; another maker avoids a shared design flaw |

Raw noise compared with the BNO085's integrated sensors (BMF055):

| Quantity | BNO085 raw | Option B | Margin then → B |
|---|---|---|---|
| Acceleration | 1.3–1.7 mg (12-bit at ±8 g) | BMI323 1.6 mg, LIS2DW12 0.8 mg | ~23 → 26–51 |
| Rotation rate | 0.12 °/s | 0.06 °/s | 69 → 139 |
| Magnetic field | 0.6–1.4 µT, 0.3 µT resolution | 0.19–0.45 µT, 0.1 µT resolution | 7–10 → 22–53 |

What it would allow (rough, about 5σ with the 3-sample rule; drift sets the real floor):
acceleration ~0.008 g (LIS2DW12 ~0.004 g), tilt 0.5–1°, rotation 0.5–1 °/s after zeroing the
gyro offset at arming, field change 1–2 µT (a ~3° rotation in the Earth's field becomes visible
to the magnetometer alone; today it takes more than ~11°).

Security gains: no closed fusion firmware (all decisions under Secure Boot on the C5); two
independent motion paths, any disagreement triggers (fail-closed); a self-test at every arming
as a physical liveness check against emulated or replayed data. A third motion sensor (2-of-3
voting) would only reduce false alarms, so two are enough.

Costs and risks:
- fusion (gravity, tilt, orientation, gyro offset at arming) moves into the firmware
  (complementary/Mahony filter, a few hundred lines) — slow rotations below the gyro threshold
  then rely on our orientation tracking and its drift;
- BMM350: no SPI (a second bus), a 1.8 V rail, offset shift after a strong magnet until a
  magnetic reset;
- protocol: new status reasons (sensor disagreement, self-test failed) → version bump;
- PCB: new pin map and placement under the mesh (the parts are smaller than the BNO085 with
  its 32 kHz crystal);
- datasheet gaps to close first: BMI323 self-test thresholds, BMM350 noise at other averaging
  settings and its Z self-test.

No common MEMS sensor offers cryptographic authentication; option B makes faking expensive
physically (two sensors, self-test), not cryptographically.
