# Bare ESP32-C5HF4 instead of the module: evaluation

Study of 2026-12-04 (C43). Question: since Wi-Fi/BLE are never used, is a board with the
bare ESP32-C5HF4 (QFN48 6 × 6 mm, 4 MB flash in the package) clearly better than the
ESP32-C5-MINI-1-N4 board? Placement attempt: `gen/study_bare_chip.py` (courtyard boxes with
the KiCad sizes, both sides, the plug's holes; not routed). Sources: ESP32-C5 Series Datasheet
v1.5 (pins, Fig. 2-2), ESP32-C5 Hardware Design Guidelines, schematic checklist
(https://docs.espressif.com/projects/esp-hardware-design-guidelines/en/latest/esp32c5/schematic-checklist.html),
research.md section 0.

## Result

| | Module board (built in `gen/`) | Bare-chip placement attempt |
|---|---|---|
| Board | 29.5 × 16.0 mm = 472 mm² | **22.0 × 15.2 mm = 334 mm²** (−7.5 mm, −29 %) |
| Width driver | module 15.4 mm | plug body 14.3 mm (15.2 mm as on the H2 boards) |
| Top side | module + plug | chip, 48 MHz crystal, 19 small passives, plug |
| Bottom courtyard area | 154 mm² | 153 mm² (same parts, on a smaller board: ~50 % occupied) |
| Parts | 29 footprints | ~47 (+18) |
| Smallest pitch | 0.5 mm (BNO085 LGA) | 0.4 mm QFN48 + exposed pad |

The placement fits without courtyard overlaps; routing is not proven. The H2 bare-chip board
(branch `h2-bare-chip`) needed 4 layers and a hand-routed crystal; here the bottom is
denser than there, so expect 1–2 mm more length after routing (estimate: 22–24 mm).

Why the bare chip wins on size here but did not on the H2: the C5 module is large (15.4 ×
21.3 mm with the antenna; the H2-MINI-1 was 13.2 × 16.6 mm), and the H2 bare-chip board had
the BNO085 on the top next to the chip, not underneath.

## Placement (study_bare_chip.py)

```mermaid
flowchart LR
  T["tip, top: 48 MHz crystal, CHIP_PU RC,<br/>VDDPST1/VDDA6-8 caps<br/>bottom: LDO, C1/C2, TP1-TP3, bulk, EN"] --- C["top: C5HF4 QFN48,<br/>VDDA1/2 LC filters, decoupling, USB 22 Ω<br/>bottom: BNO085, 32 kHz crystal, pull-ups"]
  C --- P["top: USB-A plug<br/>bottom: J2 (+y edge), ESD, LED"]
```

Chip orientation: pins 13–24 (GPIO6–10, UART0, USB, VDDPST2) face the plug and the BNO085's
bus pads underneath; pins 1–12 (VDDA6–8, 48 MHz crystal, CHIP_PU, VDDPST1, XTAL_32K) face the
tip; pins 37–48 (VDDA1–5, RF, GPIO27/28) the −y edge. The pin map can stay as on the module
board (same GPIOs), apart from the routing order.

## Parts delta (against the module board)

Per the schematic checklist; values without a number there come from Espressif's reference
schematic and must be checked against it before a build.

| Added | Qty | Note |
|---|---|---|
| ESP32-C5HF4 (QFN48 6 × 6, v1.2+) | 1 | replaces the module |
| 48 MHz crystal (2016 or 3225), ±10 ppm | 1 | ±10 ppm is for RF; USB full speed needs only ±2500 ppm, so any 48 MHz part works without the radio |
| Crystal load caps | 2 | from C_L of the crystal, then tuned (±10 ppm only matters for RF) |
| Series inductor on XTAL_P, 24 nH | 1 | checklist start value |
| VDDA1 / VDDA2 LC filters (inductor ≥ 500 mA + cap) | 2 L + 2 C | values from the reference schematic |
| VDDPST1 1 µF; VDDPST2, VDDPST3 0.1 µF | 3 | |
| VDDA3–5, VDDA6/7 (1 µF), VDDA8 | ~4 | |
| 10 µF on the VDDA rail / power entrance | 1 | the module board's 22 µF bulk can take this role |
| USB D−/D+ series resistors 22–33 Ω | 2 | checklist recommendation, near the chip |
| RF matching (CLC per band), antenna, duplexer | 0 | not fitted: "if RF is unused, don't initialize the RF stack and the RF pin can float" (checklist) |
| CHIP_PU RC 10 kΩ / 1 µF | 0 | already on the board (R1/C5) |
| VDD_SPI cap | 0 | pin 29 is NC on the C5HF4 since the v1.2 pin layout (PCN20251201) |
| Strap circuitry | 0 | same as the module board: IO28 test pad, other straps open |

About +18 parts, most of them 0402 decoupling on the top around the chip. Power: unchanged
(AP2112K, 600 mA; the 0.6 A requirement covers RF peaks).

## Hand assembly

- QFN48 at 0.4 mm pitch with a ~4 mm exposed pad: needs a stencil and hot air or a hotplate;
  bridges between the 0.2 mm pads are likely and must be checked under a microscope. The
  module has 0.85 mm-pitch pads (easier), but is MSL 3 and allows a single reflow only.
- The chip goes on the top after the bottom side (BNO085 LGA under it), like the module now:
  same two-step order, no hotplate for the second side.
- About 18 more 0402 parts, all on the top around the chip.

## Risks

| Risk | Module | Bare chip |
|---|---|---|
| 48 MHz crystal start-up and accuracy | done and tested by Espressif | own layout: short traces, ground guard, the 24 nH value; a crystal that does not start = dead board |
| Power filtering (VDDA LC filters) | inside the module | own values; wrong values mostly affect RF, which is off |
| Untested reference | Espressif's module | our first C5 bare-chip board; no reference board without RF circuitry |
| RF pins floating | n/a (antenna on the module) | allowed by the checklist when RF stays uninitialized |
| Tamper mesh | under the whole module incl. antenna: 866/875 cells before routing | smaller region, but more vias (EPAD GND vias, decoupling) in the critical area under chip and BNO: more holes |
| Physical security | flash in package either way (AR2026-001 countermeasure) | same die |
| Supply chain | module orderable (user, 2026-12-04) | chip availability and the v1.2 revision unverified |

## Cost

Not verified against distributor prices (no quote fetched). Qualitatively: the bare chip plus
~18 passives and a 48 MHz crystal is typically cheaper per unit than the module, but at the
hand-assembly quantities of this project the difference is small compared with one failed
board (QFN rework, crystal debugging).

## Recommendation

The bare chip is clearly **smaller** (≈ 22–24 × 15.2 mm against 29.5 × 16.0 mm), not clearly
**better** overall: it adds the crystal and power-filter design, a 0.4 mm QFN for hand
assembly, ~18 parts and more mesh holes, without a tested reference. It was therefore not
built in this step. Suggested order:

1. Route and build the module board (fallback that works, as `gen/` stands now).
2. If the stick length matters (design goal "smallest practical package"), make the bare
   chip the next board revision on its own branch: footprint QFN-48 6 × 6 P0.4 (land pattern
   from Espressif's file), the reference schematic's power section copied exactly, the
   48 MHz crystal hand-routed and locked like the 32 kHz one, the mesh region over chip and
   BNO. Decision for the user.
