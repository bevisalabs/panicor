# Battery-supported variant: concept

Study of 2026-11-30 (C33 side task), read-only. Runtimes and currents are **estimates**
(verify with a power profiler); facts come from the repo and datasheet-class values.

## Summary

- **Main gain:** the tamper mesh stays live while the dongle is unplugged. That closes the
  gap `hardening.md` names (no battery: nothing is checked while unplugged, a carefully
  repaired line passes at the next boot). The dongle becomes continuous custody evidence.
- **Not a gain:** the host still cannot wipe anything while it is off or suspended. Brownout
  resilience is worth almost nothing: any USB interruption already ends the session, fail
  closed.
- **New risk, must be designed in:** a battery-powered dongle does not power-cycle when it is
  plugged in elsewhere, so the boot-count check goes blind. A VBUS-attach counter must replace
  it.
- **Verdict:** useful for one threat model (opening or emulating the dongle while it is away
  from the host). Hardware medium, firmware high.
- **Recommendation:** on the ESP32-C5 respin. Rechargeable coin cell, mesh checked by the C5's
  low-power core, continuity flag + attach counter. No LiPo, no BNO085 standby. A supercap alone
  is not worth it.

## What it adds

- **Mesh live while unpowered.** `tamper.c` already latches into NVS, counts and burns the
  BLOCK3 marker; with a battery that path runs while unplugged too: cut-and-repair and
  inserting a fake sensor (C10) are caught when they happen.
- **Continuity attestation.** "Monitored without a gap since session N" in RTC memory; a cold
  boot (battery empty/removed) clears it; STATUS reports "continuity lost". "Was it touched
  while away?" becomes yes / no / unknown (battery died).
- **Motion while unattended** (only if cheap): needs an explicit "seal" from the host,
  otherwise a dongle in a pocket floods the log; a logged event, host policy decides.
- **Removal detection:** VBUS sense on a powered port; from an unpowered host hard (sensing
  the host's 15 kΩ pull-downs, to verify).
- **Relative clock:** low-power timer ticks calibrated against host time at each session
  ("about 3 h 10 min after unplug"); RC drift a few percent; a 32 kHz crystal needs the
  XTAL_32K pins the mesh uses today (`design.py` pins 12/13).
- **Host suspend:** motion during S3 recorded and reported at resume (evidence only; a cold
  boot of a suspended machine is not stopped).

## What it does not add, new risks

Does not add: any action while the host is off; anything against an attacker with the
running, unlocked machine; anything about the laptop when the user carries the dongle away.

1. **Boot-count property lost** (fact: `record.rs` allows boot +1 per session). Needs a
   `usb_attach_count` (VBUS rising edges) under the same "+1 per session" rule.
2. **Depletion as an attack:** waiting or loading the cell resets continuity (= today's
   unpowered state). Policy: refuse arming after continuity loss until `reconfirm`, or warn.
   The power path must block discharge/backfeed through the USB pins.
3. **Battery removal:** the cell sits inside the potting, removal breaks the mesh; a low cell is
   depletion (continuity lost), not tamper.
4. **Event storage:** encrypted NVS, a small hash-chained ring of `(ticks, cause)`; flash
   writes draw tens of mA for ms → bulk cap on a coin cell; burning the eFuse marker on battery
   needs a supply check or waits for VBUS (the NVS flag is written at once).
5. Longer runtime exposure of a powered dongle in an attacker's hands (minor with Secure Boot
   and the TLS client check).
6. **LiPo in a potted stick:** swelling cracks the potting, charging heat, protection IC,
   IEC 62133 / UN38.3. Strong reason against.

## Hardware

| Option | Size | Capacity | Notes |
|---|---|---|---|
| Supercap 0.1–0.5 F | small | ~0.2 mAh usable at 0.5 F | hours to ~1 day; bridges brownouts for seconds |
| **Li-Mn coin ML1220 (rechargeable)** | 12.5 × 2 mm | ~15–17 mAh | trickle charge via resistor+diode from 3V3; needs ≥100 µF buffer |
| CR1220 primary | 12.5 mm | ~35–40 mAh | no charging, not replaceable in potting |
| LiPo pouch 30–40 mAh | ~4 × 12 × 30 mm | 30–40 mAh | charger (MCP73831/BQ25101) + protection; thicker stick |

CR2032 (20 mm) does not fit the 15.2 mm board width (fact, `design.py` / C11).

Energy budget (estimates):

- MCU floor: ~7 µA H2 deep sleep (datasheet typical); C5 ~10 µA class (verify).
- Mesh check on the C5: LP core at 1 Hz, < 1 ms → < 1 µA average.
- Mesh check on the H2: **no low-power core** (fact): a normal deep-sleep wake runs the
  bootloader with Secure Boot verification (~100 ms at ~15 mA → ~1.5 mA at 1 Hz, not viable);
  a wake stub (verify on the H2) ~5–10 µA.
- LDO: the AP2112K draws ~55 µA quiescent (fact) → nano-Iq LDO (TPS7A02 class, ~25 nA).
- BNO085 kept on: hundreds of µA to ~1 mA; its sleep detects nothing. A nano-power
  accelerometer (ADXL362 ~0.3 µA, LIS2DW12 ~1 µA) is the right motion witness, and a second
  independent sensor helps against emulation (C10).

| Configuration | Average | ML1220 | 40 mAh LiPo | 0.5 F supercap |
|---|---|---|---|---|
| Mesh only (C5) | ~12–15 µA | ~6 weeks | ~3 months | ~0.5–1 day |
| + accelerometer | ~15 µA | ~6 weeks | ~3 months | ~0.5–1 day |
| + BNO085 on | ~1 mA | ~15 h | ~1.5 days | ~15 min |

PCB changes against `design.py`: U3 → nano-Iq LDO; power path (ideal diode / TPS2113A or
Schottky OR-ing), charger, bulk cap; VBUS sense GPIO; optional accelerometer (one more CS) or a
BNO085 load switch; mesh to LP-capable pins (C5: LP GPIO0–6); optional 32 kHz crystal; check
whether a C5 module brings out a separate battery domain. The cell goes on the bottom next to
the BNO085, likely making the 31.5 mm board longer.

## Firmware and protocol

Changes: an unattended state machine (VBUS lost or host "seal" → deep sleep, LP core checks
the mesh at 1 Hz, accelerometer interrupt as wake source, events through the existing `latch()`
or into the motion log); a hash-chained NVS log (ticks, cause, battery level); counters
`usb_attach_count`, `unattended_events`, a continuity bit with its starting session; protocol
v9: device→host `UNATTENDED` after STATUS (like LOG), new counters and continuity in STATUS
(docs, `gen.py`, both codecs, simulator, interop); host: record keeps the attach count and log
chain, policy per event class; host wall time in CONFIG, device reports ticks since.

Unchanged: the **frozen update mode** (no new fields in UPDATE_STATE; updates run with VBUS
anyway), armed-session behaviour, fail-closed link rules, eFuse marker semantics.

## Verdict

Useful against an attacker who reaches the dongle away from the host (open potting, insert an
emulator, repair the mesh, plug back in): the open C10 / `hardening.md` gap. Moderately useful
as evil-maid evidence with a dongle left in a laptop that is off or suspended. Not useful
against seizure of the running machine (already covered).

| Area | Complexity | Main work |
|---|---|---|
| Hardware | medium (coin cell), high (LiPo) | power path, charger, nano-Iq LDO, layout and potting with a cell |
| Firmware | high | LP-core program, sleep state machine, persistent log, power measurement |
| Protocol / host | medium | additive v9 message, attach counter in the record rules, policy, sim + interop |
| Test | medium | power profiling, depletion/continuity tests in the simulator |

Steps: (1) **not** a supercap for brownout only; (2) minimal useful variant: ML1220, nano-Iq
LDO, power path, VBUS sense, mesh on the C5 LP core at 1 Hz, continuity bit +
`usb_attach_count` + tamper latching on battery, no unattended motion; (3) full variant: add
a nano-power accelerometer with "seal", the motion log, optionally a 32 kHz crystal.

**Wait for the ESP32-C5 move**: the H2 has no LP core, 1 Hz mesh checks would rest on an
unverified wake stub, and the C5 respin changes module, pin map and PCB anyway. One cheap check
first: measure the H2 devkit's deep-sleep and wake-stub current.
