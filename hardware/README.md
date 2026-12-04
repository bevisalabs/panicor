# panicor hardware

USB-A stick, **28.0 × 16.0 mm, 4 layers**: ESP32-C5-MINI-1U-N4 on top at the tip, BNO085
(SPI) on the bottom directly under the module, AP2112K LDO, USBLC6 ESD, tamper mesh on
In2.Cu (PLAN.md C11, C43). There is no secure element: the device key is a P-256 key in an
eFuse block of the ESP32-C5. Parts: [BOM.md](BOM.md). Sensor binding:
[../docs/sensor-wiring.md](../docs/sensor-wiring.md). Sources and datasheet values:
[research.md](research.md). The ESP32-H2 boards are in the git history only (last H2 state:
commit `f37bad2`, branches `h2-module-bottom-bno`, `h2-bare-chip`).

> **Placed, not routed (2026-12-04).** The C5 board is generated up to placement. Routing,
> the tamper mesh, ERC, DRC and the netlist check need KiCad and Freerouting, which were not
> available; see "Status". Nothing has been reviewed by a person or built yet.

## Module choice

ESP32-C5-MINI-1U-N4 (15.4 × 15.4 mm, ESP32-C5HF4 with 4 MB flash in the package, antenna
connector): the smallest ESP32-C5 module. It has no PCB antenna, so there is no copper
keep-out: the module sits right at the tip and the whole area under it carries the BNO085
and the tamper mesh. The connector stays empty (the radio is never started). The
ESP32-C5-MINI-1-N4 has the same pads but is 21.3 mm long with an antenna keep-out; a bare
ESP32-C5HF4 (QFN48) would save at most ~0.8 mm of width for a 48 MHz crystal layout and
about a dozen more parts. Details and sources: research.md section 0.

Chip revision **v1.2 or newer** is required by the release firmware (docs/c5-release.md);
check the module marking / PW number when ordering.

## Layout

```mermaid
flowchart LR
  M["tip, top: ESP32-C5-MINI-1U<br/>bottom: BNO085, 32 kHz crystal,<br/>pull-ups, decoupling, EN RC, TP1-TP3<br/>In2: tamper mesh"]
  M --- A["top: ESD, LDO, LED<br/>bottom: LDO caps, J2 switch loop, R12"]
  A --- J["USB-A plug"]
```

Stack-up: F.Cu signals + GND pour, In1.Cu GND plane, In2.Cu tamper mesh (under the whole
module) and +3V3 plane (right of it), B.Cu signals + GND pour.

The module is rotated so that its pin row 16–30 faces the plug: USB D−/D+ go straight to the
ESD chip and the plug, and IO8/IO9/IO10 face the BNO085's MISO/SCK/CS pads (same order,
1.6–1.8 mm, one via each). MOSI goes to IO15 on the other side of the USB pins (3.5 mm). INT,
WAKE and the BNO's NRST are on the module's −y row (IO24, RX0, EN). D+/D− swap order between
the module (D+ on −y) and the plug (D− on −y): one crossing with a via, harmless at full speed.

Tamper mesh: `gen_pcb.py` (add_mesh) draws it after routing, as on the H2 board: a single
0.15 mm line at 0.3 mm pitch along a spanning tree of the free cells of a 0.6 mm grid on In2
under the module (x 49.4 … 65.0), both ends at module pins 8/9 (IO4 drives, IO5 reads) via
two pre-routed vias inside the pad ring. Each via in the region is a hole in the mesh.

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
| 49 | ANT2 | – | open | radio unused |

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
| `gen/route.sh` | autorouting with Freerouting (third-party Java tool), then re-import |
| `gen/fab.sh` | ERC, netlist check, DRC with schematic parity, Gerbers, drill, BOM, CPL, PDFs → `fab/` |
| `gen/check_netlist.py` | compares KiCad's netlist with `design.py` |
| `lib/panicor.pretty` | footprints from kicad-footprints 10.0.8; `ESP32-C5-MINI-1U` from Espressif's KiCad library (see `lib/LICENSE.md`) |

The generated KiCad files can be opened and edited in KiCad directly. Regenerating
overwrites them, so either keep editing in KiCad from now on, or change `design.py` /
`layout.py` / `gen_*.py` and regenerate: do not mix the two.

## Status

- Schematic and project regenerated (`gen_sch.py`, `gen_pro.py`): 29 board parts, U1 with all
  65 pins in the symbol.
- Placement in `layout.py`, checked with `check_place.py`: 0 violations (courtyards, pad
  clearance 0.127 mm, 0.3 mm to the edge, the pre-routed mesh leads, crystal and GND tracks).
  Straight-line module → BNO lengths: CS 1.6, SCK 1.6, MISO 1.8, MOSI 3.5, INT 6.1, WAKE 6.6 mm.
- `panicor.kicad_pcb` is **not in the repository**: `gen_pcb.py` needs KiCad's `pcbnew`
  module, which was not installed. The H2 board file was removed (git history).
- **Still to do, with KiCad and the Freerouting go-ahead:**
  1. `python3 hardware/gen/gen_pcb.py` (board + `panicor.dsn`); fix whatever its own
     checks report.
  2. `hardware/gen/route.sh` (Freerouting); the 3V3 and EN nets are the long ones.
  3. `hardware/gen/fab.sh`: ERC, netlist check against `design.py` (check_netlist.py),
     DRC with schematic parity; mesh coverage from the `gen_pcb.py --ses` output.
  4. Review checklist below, then the PLAN/README numbers (lengths, vias, mesh cells).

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
   then open the board in KiCad, check the result, and clean up where needed. Results vary
   between runs; repeat until `fab.sh` reports 0 unconnected.
2. **Interactively in KiCad**: open `panicor.kicad_pcb`, route with `X`. Suggested order:
   1. USB D+/D−: from U1 pins 24/23 via U2 to J1 pins 3/2 (one crossing, one via).
   2. 3V3 from U3 to module pin 3 (C3/C4 at the pin, bottom), the BNO (C6/C7) and the pull-ups.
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
- [ ] ESP32-C5-MINI-1U footprint against datasheet v1.4, Figure 11-2: pin 1 position, 0.85 mm
      pitch, the 3 × 3 ground pad. The module body (15.4 ± 0.2 mm) leaves 0.1–0.5 mm to the
      board edges; its courtyard touches them.
- [ ] Module revision v1.2+ (marking / PW number), MSL 3 handling, one reflow only.
- [ ] BNO085 land pattern (KiCad LGA-28: pads extend ~0.1 mm beyond the body, fine for hot air).
- [ ] BNO085 pin 1 orientation on the silkscreen/fab drawing (bottom side).
- [ ] LDO input/output capacitors C1/C2 under U3 (bottom); 22 µF + 100 nF at module pin 3.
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

1. Bottom side first with stencil and hotplate: U4 (BNO085), Y1, J2, passives. Inspect.
2. Top side with stencil and hot air (the board now has parts underneath, so no hotplate):
   U2, U3, passives, D1, J1, and the module U1 last (MSL 3: baked or from a fresh bag; it
   must see a single reflow).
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
