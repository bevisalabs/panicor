# panicor hardware

USB-A stick, **29.5 × 16.0 mm, 4 layers**: ESP32-C5-MINI-1-N4 on top (antenna end at the
tip), BNO085 (SPI) on the bottom directly under the module, AP2112K LDO, USBLC6 ESD, tamper
mesh on In2.Cu (PLAN.md C11, C43). There is no secure element: the device key is a P-256 key
in an eFuse block of the ESP32-C5. Parts: [BOM.md](BOM.md). Sensor binding:
[../docs/sensor-wiring.md](../docs/sensor-wiring.md). Sources and datasheet values:
[research.md](research.md). The ESP32-H2 boards are in the git history only (last H2 state:
commit `f37bad2`, branches `h2-module-bottom-bno`, `h2-bare-chip`). Bare-chip alternative:
[bare-chip-evaluation.md](bare-chip-evaluation.md).

> **Routed (2026-12-04, Freerouting 2.6.0).** ERC clean, netlist identical to `design.py`,
> DRC with schematic parity clean at all severities, Gerbers produced. Not reviewed by a
> person or built yet: go through the checklist below before ordering.

![The board from both sides](../docs/images/board.png)

Rendered by `gen/render.py`; run it again after a change of the board.

## Module choice

ESP32-C5-MINI-1-N4 (15.4 × 21.3 mm, ESP32-C5HF4 with 4 MB flash in the package, PCB
antenna). The MINI-1U-N4 (15.4 × 15.4 mm, antenna connector) would be smaller but is not
orderable (2026-12-04). Both have the same pads and pin numbers.

The radio is never started, so Espressif's antenna keep-out does not apply here: the
footprint's keep-out rule area is removed, and the area under the antenna is used like the
rest of the board: bottom parts (LDO, its caps, J2), the GND pours on F/B, the In1 GND plane
and the tamper mesh on In2. The antenna on the module stays unconnected copper. Because the
module ends right where the plug's courtyard begins, the LDO, ESD and LED moved to the
bottom; the board is 29.5 mm long (4.4 mm less than putting them on top after the module).

Chip revision **v1.2 or newer** is required by the release firmware (docs/c5-release.md);
check the module marking / PW number when ordering.

### What to order (decided 2026-12-04, PLAN.md C43)

Requirements: an ESP32-C5**HF4** inside (4 MB flash in the chip package: Espressif's
countermeasure for advisory AR2026-001, and it keeps IO15 free), chip revision v1.2 or newer
(PCN20251201; v1.0 stock is still sold), as small as possible.

| Variant | Size (mm) | Chip | Status | Change to this design |
|---|---|---|---|---|
| **ESP32-C5-MINI-1-N4** | 15.4 × 21.3 | C5HF4 | **order this**: available | none (this board) |
| ESP32-C5-MINI-1U-N4 | 15.4 × 15.4 | C5HF4 | preferred if it becomes orderable (not at LCSC, Mouser, DigiKey on 2026-12-04) | same pads and pin numbers; the board can shrink (first placement: 28.0 mm) |
| ESP32-C5-WROOM-1U-N4 | 18.0 × 21.2 × 3.3 | C5HF4 | fallback if the MINI-1-N4 is not available | new footprint (29 pads), new placement and routing; board ~18.5–19 mm wide; same GPIOs, so `board.h` stays |
| ESP32-C5-WROOM-1(U)-N8R8 and other `R` variants | 18.0 × 21.2 / 27.5 | C5HR2 / C5HR8 | **not** to be used | flash is a separate chip in the module (no in-package flash, AR2026-001), IO15 is the PSRAM chip select (MOSI would have to move); PSRAM and more flash are not needed |
| bare ESP32-C5HF4 (QFN48) | board ~22 × 15.2 | C5HF4 | possible next revision | own 48 MHz crystal and supply filtering, ~18 more parts, `bare-chip-evaluation.md` |

Sources: ESP32-C5-MINI-1/MINI-1U datasheet v1.4, ESP32-C5-WROOM-1/WROOM-1U datasheet v1.3
(Tables 1-1, 1-2, 3-1: ordering codes, embedded chip, IO15 = SPICS1 with PSRAM), PCN20251201.

## Layout

```mermaid
flowchart LR
  A["tip, top: module antenna<br/>bottom: LDO U3, C1, C2, J2, R12"] --- M["top: module pad field<br/>bottom: BNO085, 32 kHz crystal,<br/>pull-ups, decoupling, EN RC, TP1-TP3"]
  M --- J["top: USB-A plug<br/>bottom: ESD U2, LED D1, R7"]
```

Stack-up: F.Cu signals + GND pour, In1.Cu GND plane, In2.Cu tamper mesh (under the whole
module, antenna included) with a GND fill around the line and GND under the plug, B.Cu
signals + GND pour. No 3V3 plane: 3V3 is routed (the LDO sits under the antenna).

The module is rotated so that its pin row 16–30 faces the plug: USB D−/D+ run to the plug's
pads with the ESD chip underneath (bottom, one via per line), and IO8/IO9/IO10 face the
BNO085's MISO/SCK/CS pads (same order, 1.6–1.8 mm, one via each). MOSI goes to IO15 on the
other side of the USB pins (3.5 mm). INT, WAKE and the BNO's NRST are on the module's −y row
(IO24, RX0, EN). D+/D− swap order between the module (D+ on −y) and the plug (D− on −y): one
crossing, harmless at full speed. The LED is on the bottom (no room on the top).

Tamper mesh: `gen_pcb.py` (add_mesh) draws it after routing, as on the H2 board: a single
0.15 mm line at 0.3 mm pitch along a spanning tree of the free cells of a 0.6 mm grid on In2
under the whole module (x 49.45 … 71.2), both ends at module pins 8/9 (IO4 drives, IO5
reads) via two pre-routed vias inside the pad ring. Each via in the region is a hole in the
mesh. Before routing (only the two lead vias): 866 of 875 cells, 312 mm², 1040 mm of line;
after routing: see "Status".

## Pin map (for `firmware/main/board.h`)

| Module pin | GPIO | Net | Connects to | Function |
|---|---|---|---|---|
| 20 | IO8 | BNO_MISO | BNO085 pad 20 H_SDA/H_MISO | SPI MISO (GPIO matrix) |
| 21 | IO9 | BNO_SCK | BNO085 pad 19 H_SCL/SCK | SPI clock |
| 22 | IO10 | BNO_CS | BNO085 pad 18 H_CSN, R9 10 kΩ to 3V3 | chip select (idle high while booting) |
| 26 | IO15 | BNO_MOSI | BNO085 pad 17 SA0/H_MOSI | SPI MOSI |
| 32 | IO24 | BNO_INT | BNO085 pad 14 H_INTN | data ready, active low (internal pull-up on) |
| 40 | IO12 (RX0) | BNO_WAKE | BNO085 pad 6 PS0/WAKE, R8 10 kΩ to 3V3 | high through reset = SPI strap; then active-low WAKE. UART0 RX is no console input |
| 45 | EN | EN | BNO085 pad 11 NRST; R1 10 kΩ to 3V3, C5 1 µF to GND | common reset (PLAN.md C12): no BNO reset GPIO |
| 8 | IO4 | MESH | tamper mesh end A (In2) | mesh drive (`BOARD_MESH_OUT`), LP GPIO |
| 9 | IO5 | MESH | tamper mesh end B (In2) | mesh read (`BOARD_MESH_IN`), LP GPIO |
| 31 | IO23 | LED | R7 1 kΩ → D1 → GND | status LED, active high |
| 10 | IO6 | SW_IN | R12 1 kΩ → J2 pin 1; J2 pin 2 = GND | switch loop (`CONFIG_PANICOR_SWITCH_GPIO=6`), internal pull-up, high = open; LP GPIO |
| 4 | IO28 | BOOT | TP1 | boot strap (pull-up inside): low at reset = ROM download over USB |
| 23 / 24 | IO13 / IO14 | USB_DN / USB_DP | U2 → J1 | USB-Serial-JTAG (panicor link, flashing) |
| 39 | IO11 (TX0) | – | not connected | console output (no pad; the console also runs over USB) |
| 16 / 17 | IO0 / IO1 | – | free | XTAL_32K_P/N, kept for a 32 kHz crystal (battery variant) |
| 6, 7, 19, 33, 34, 35 | IO2, IO3, IO7, IO25, IO26, IO27 | – | open | strapping pins, nothing attached |
| 49 | – | – | NC on the MINI-1 | |

BNO085 pins without an ESP32 GPIO: PS1 (pad 5) and VDD/VDDIO on 3V3, BOOTN (pad 4) 10 kΩ
pull-up (R2) only, ENV_SCL/ENV_SDA 2.2 kΩ pull-ups (R3/R4), CLKSEL0 to GND, 32.768 kHz
crystal Y1 with 18 pF (C9/C10) on XIN32/XOUT32 — unchanged from the H2 board
(docs/sensor-wiring.md).

Rules applied: no strapping pin (IO2, IO3, IO7, IO25–IO28) carries a sensor-driven signal or
an external pull (IO28 only has the boot test pad); IO13/IO14 are USB; IO11 stays the
console TX; the mesh is on LP GPIOs other than IO0/IO1. The devkit (C40) uses other GPIOs for
SPI; only the mesh pair IO4/IO5 and WAKE = IO12 are the same.

## Files

| File | Content |
|---|---|
| `gen/design.py` | **Source of truth**: parts, values, LCSC/MPN, pin → net |
| `gen/layout.py` | board outline, placement, hand-routed copper, mesh geometry (plain Python) |
| `gen/gen_sch.py` | writes `lib/panicor.kicad_sym` and `panicor.kicad_sch` |
| `gen/gen_pro.py` | writes `panicor.kicad_pro` (JLCPCB design rules, net classes) |
| `gen/gen_pcb.py` | writes `panicor.kicad_pcb` from `layout.py`: footprints, nets, outline, planes, pours, edge keep-out; exports `panicor.dsn` for routing; after routing the tamper mesh, stitching and plane fix-up vias. Needs KiCad's `pcbnew` |
| `gen/check_place.py` | placement check without KiCad: courtyards, pad clearance, board edge, hand-routed copper, BNO line lengths |
| `gen/study_bare_chip.py` | placement study for the bare ESP32-C5HF4 ([bare-chip-evaluation.md](bare-chip-evaluation.md)); not a generator |
| `gen/route.sh` | autorouting with Freerouting (third-party Java tool), then re-import |
| `gen/fab.sh` | ERC, netlist check, DRC with schematic parity, Gerbers, drill, BOM, CPL, PDFs → `fab/` |
| `gen/check_netlist.py` | compares KiCad's netlist with `design.py` |
| `lib/panicor.pretty` | footprints from kicad-footprints 10.0.8; `ESP32-C5-MINI-1` from Espressif's KiCad library (see `lib/LICENSE.md`) |

The generated KiCad files can be opened and edited in KiCad directly. Regenerating
overwrites them, so either keep editing in KiCad from now on, or change `design.py` /
`layout.py` / `gen_*.py` and regenerate: do not mix the two.

## Status

- Schematic: ERC 0 errors, 0 warnings; netlist (`check_netlist.py`) 117 connected pins, 0
  mismatches. 29 board parts.
- Board: 29.5 × 16.0 mm, 4 layers, **routed with Freerouting 2.6.0** (`route.sh`, 2026-12-04:
  4 passes, about 25 s; 0 unrouted). In1 (GND plane) and In2 (mesh) carry no routed
  tracks: both are switched off for Freerouting in `panicor.rules`.
  - DRC with schematic parity, all severities: **0 violations, 0 unconnected, 0 footprint
    errors**.
  - 34 vias (0.6/0.3 mm), 27 of them under the module (holes in the mesh).
  - Tracks 0.15 mm (two segments necked to 0.112 mm at fine pads), power included: about
    0.1 A total without radio. VBUS 30 mm, 3V3 70 mm.
  - BNO085 lines: MISO 2.5, SCK 3.0, MOSI 4.9, INT 6.5, WAKE 7.2, CS 7.8 mm, one via each;
    32 kHz crystal pre-routed (XI 4.0, XO 6.3 mm, no vias). EN (BNO NRST) 16.8 mm, 2 vias.
  - USB D− 9.2 mm, D+ 12.8 mm, one via each (full speed: the mismatch does not matter).
- Tamper mesh (In2, after routing): **755 of 875 cells, 272 mm², line 907 mm**, single line
  IO4 → IO5. Coverage (points within 0.3 mm of the line): 90.7 % of the module region,
  85 % under the BNO085 (the gaps are the bus vias around it), 98 % under the 32 kHz crystal.
- Fabrication outputs (`fab.sh`, not in git): `hardware/fab/panicor-gerber-jlcpcb.zip`
  (Gerbers F/In1/In2/B, masks, paste, silk, edge, PTH/NPTH drill), `panicor-bom.csv`,
  `panicor-cpl.csv`, `panicor-schematic.pdf`, `panicor-assembly-top.pdf`,
  `panicor-assembly-bottom.pdf`, `erc.rpt`, `drc.rpt`.
- Rerouting gives a different result each run; rerun `route.sh` and `fab.sh` after any change.

## Fabrication data (for the order)

| Item | Value |
|---|---|
| Layers | 4: F.Cu signals + GND pour; In1.Cu GND plane; In2.Cu tamper mesh line + GND; B.Cu signals + GND pour |
| Thickness | 1.6 mm (check against the plug's drawing: CNC Tech 1001-011-01101) |
| Board | 29.5 × 16.0 mm, rounded tip corners (0.8 mm); the plug overhangs the +x edge |
| Vias | 0.6 mm pad / 0.3 mm drill, through only, **tented** |
| Track / space | min 0.1 mm / 0.127 mm (mostly 0.15 mm tracks); mesh 0.15 mm line, 0.15 mm gap on In2 |
| Copper to edge | ≥ 0.3 mm |
| Holes | plug: 2 NPTH 1.1 mm, 2 plated slots 2.5 × 0.9 mm (shield tabs) |
| Finish | ENIG (flat pads for the two LGAs/QFN-like module) |
| Assembly | both sides; stencils for top and bottom |

## Build the board files

```
python3 hardware/gen/gen_pro.py
python3 hardware/gen/gen_sch.py
python3 hardware/gen/check_place.py
python3 hardware/gen/gen_pcb.py        # needs KiCad (pcbnew)
```

### Routing

Either:

1. **Freerouting** (automatic):
   ```
   FREEROUTING_JAR=~/.local/share/freerouting/freerouting.jar hardware/gen/route.sh
   ```
   `route.sh` takes the jar from `FREEROUTING_JAR`, default
   `~/.local/share/freerouting/freerouting.jar`; it uses the Freerouting 2.x command line
   (`-de/-dr/-do/-mp`, `--gui.enabled=false`), so any 2.x release jar, with Java (present:
   OpenJDK 27). It regenerates the board and the DSN itself.
   then open the board in KiCad, check the result, and clean up where needed. Results vary
   between runs; repeat until `fab.sh` reports 0 unconnected.
2. **Interactively in KiCad**: open `panicor.kicad_pcb`, route with `X`. Suggested order:
   1. USB D+/D−: from U1 pins 24/23 to J1 pins 3/2 (one crossing), a via each to U2 (bottom).
   2. VBUS from J1 pin 1 to U3 under the antenna; 3V3 from U3 to module pin 3 (C3/C4 at the
      pin, bottom), the BNO (C6/C7) and the pull-ups.
   3. The BNO085 bundle: IO8/IO9/IO10 straight to pads 20/19/18, MOSI to IO15, INT to IO24,
      WAKE to RX0, NRST to EN (R1/C5 at module pin 45).
   4. The rest (LED, J2, TP1).

   Refill the zones afterwards (`B`).

### Checks and fabrication outputs

```
hardware/gen/fab.sh            # fails unless ERC/DRC are clean
hardware/gen/fab.sh --preview  # PDFs, BOM, CPL from an unrouted board
```

Upload `fab/panicor-gerber-jlcpcb.zip` to JLCPCB: 4 layers, 1.6 mm, tented vias, stencils
for both sides.

## Review checklist

- [ ] USB-A plug J1: plug protrudes past the board edge; contact side up matches a host port
      (USB-A is not reversible: the CNC Tech footprint puts the contacts on the top side).
- [ ] Plug footprint against the CNC Tech 1001-011-01101 drawing; tab holes and edge position.
      The plug body (14.3 mm) is narrower than the board (16.0 mm).
- [ ] ESP32-C5-MINI-1 footprint against datasheet v1.4, Figure 11-1: pin 1 position, 0.85 mm
      pitch, the 3 × 3 ground pad, antenna toward the tip. The module body (15.4 ± 0.2 mm wide)
      leaves 0.1–0.5 mm to the board edges; its courtyard touches them.
- [ ] Antenna keep-out deliberately ignored (copper and parts under the antenna): acceptable
      only while the radio stays off.
- [ ] Module revision v1.2+ (marking / PW number), MSL 3 handling, one reflow only.
- [ ] BNO085 land pattern (KiCad LGA-28: pads extend ~0.1 mm beyond the body, fine for hot air).
- [ ] BNO085 pin 1 orientation on the silkscreen/fab drawing (bottom side).
- [ ] LDO input/output capacitors C1/C2 next to U3 (bottom, under the antenna); 22 µF + 100 nF at
      module pin 3. LED D1 on the bottom: visible through the enclosure?
- [ ] Track run of D+/D−, the 3V3 path from U3 to module pin 3, nothing routed under the
      crystal between its pads.
- [ ] Strapping: IO28 (TP1) pulled up internally, IO27 pulled up internally, IO2/IO3/IO7/
      IO25/IO26 open (IO7 is the JTAG source strap, ignored while `EFUSE_JTAG_SEL_ENABLE` = 0).
- [ ] J2 (JST SH side entry): which side the cable enters (opening assumed at the +y edge),
      and whether it can stay reachable once the stick is potted.
- [ ] Test pads reachable after potting/heat-shrink, or drop them for the final enclosure.
- [ ] Tamper mesh on In2: continuous from pin 8 to pin 9, coverage under the BNO085.
- [ ] Crystal load caps (18 pF) per `docs/sensor-wiring.md`.

## Assembly order (hand soldering)

1. Bottom side first with stencil and hotplate: U4 (BNO085), Y1, U2, U3, D1, J2, passives.
   Inspect.
2. Top side with stencil and hot air (the board now has parts underneath, so no hotplate):
   J1, then the module U1 (MSL 3: baked or from a fresh bag; it must see a single reflow).
3. Measure: VBUS–GND, 3V3–GND not shorted; continuity of the mesh between module pins 8
   and 9 (a few ohms) and no contact to GND.
4. First power-up from a current-limited USB port; 3V3 present, LED off.
5. Flash over the USB plug (USB-Serial-JTAG). If the firmware does not respond, hold TP1
   "IO28" to GND while plugging in (ROM download mode). Then run `panicor-provision info`.

## License

Copyright (C) 2026 The panicor authors.

This source describes Open Hardware and is licensed under the CERN-OHL-S v2
([LICENSE](LICENSE)). You may redistribute and modify this source and make products using it
under the terms of the CERN-OHL-S v2 (https://ohwr.org/cern_ohl_s_v2.txt). This source is
distributed WITHOUT ANY EXPRESS OR IMPLIED WARRANTY, INCLUDING OF MERCHANTABILITY, SATISFACTORY
QUALITY AND FITNESS FOR A PARTICULAR PURPOSE. Please see the CERN-OHL-S v2 for applicable
conditions.

Source location: this repository's `hardware/` folder. As per CERN-OHL-S v2 section 4, should
you produce hardware based on this source, you must where practicable maintain the Source
Location visible on the external case or other products you make using this source.

The KiCad footprints in `lib/panicor.pretty/` keep their own license
([lib/LICENSE.md](lib/LICENSE.md)).
