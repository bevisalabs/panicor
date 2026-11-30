# panicor hardware

USB-A stick, 31.5 × 15.2 mm, 4 layers: ESP32-H2-MINI-1-H4S on top, BNO085 (SPI) on the
bottom directly under the module, AP2112K LDO, USBLC6 ESD, tamper mesh on In2.Cu
(branch `h2-module-bottom-bno`, PLAN.md C11). There is no secure element: the device key is a P-256 key in an eFuse block of the
ESP32-H2. Parts: [BOM.md](BOM.md). Sensor binding: [../docs/sensor-wiring.md](../docs/sensor-wiring.md).
Sources and datasheet values: [research.md](research.md).

> **Review before fabrication.** The schematic and the layout are generated and checked by
> ERC, DRC and schematic parity, but they have not been reviewed by a person or built yet.
> Go through the checklist below in KiCad before ordering.

## Layout

```mermaid
flowchart LR
  T["tip: module antenna<br/>(copper keep-out)"] --- M["top: ESP32-H2-MINI-1<br/>bottom: BNO085, crystal,<br/>pull-ups, C3-C10<br/>In2: tamper mesh"]
  M --- A["top: LED, LDO, ESD<br/>bottom: TP1-TP3"]
  A --- J["USB-A plug"]
```

Stack-up: F.Cu signals + GND pour, In1.Cu GND plane, In2.Cu tamper mesh (under the module)
and +3V3 plane (right of it), B.Cu signals + GND pour.

The BNO085 sits on the bottom under the module's pin row 12–24, so SCK, MOSI, INT and MISO
are one via each (2.5–5 mm) between the two packages. The pin map is `firmware/main/board.h`.

Tamper mesh: `gen_pcb.py` (add_mesh) draws it after routing: a single 0.15 mm line at
0.3 mm pitch along a spanning tree of the free cells of a 0.6 mm grid, both ends at module
pins 12/13 (IO13 drives, IO14 reads). The rest of the mesh region on In2 is GND. Each via in
the region is a hole in the mesh; the generator prints the coverage (routed: 320 of 437 cells).
Freerouting does not route on In2 (`panicor.rules`, layer switched off).

## Files

| File | Content |
|---|---|
| `gen/design.py` | **Source of truth**: parts, values, LCSC/MPN, pin → net |
| `gen/gen_sch.py` | writes `lib/panicor.kicad_sym` and `panicor.kicad_sch` |
| `gen/gen_pro.py` | writes `panicor.kicad_pro` (JLCPCB design rules, net classes) |
| `gen/gen_pcb.py` | writes `panicor.kicad_pcb`: footprints, nets, placement, outline, GND pours, antenna keep-out; exports `panicor.dsn` for routing |
| `gen/route.sh` | autorouting with Freerouting (third-party Java tool), then re-import |
| `gen/fab.sh` | ERC, netlist check, DRC with schematic parity, Gerbers, drill, BOM, CPL, PDFs → `fab/` |
| `gen/check_netlist.py` | compares KiCad's netlist with `design.py` |
| `lib/panicor.pretty` | footprints from kicad-footprints 10.0.8; `ESP32-H2-MINI-1` is derived from `ESP32-C6-MINI-1` (same land pattern, see `lib/LICENSE.md`) |

The generated KiCad files can be opened and edited in KiCad directly. Regenerating
overwrites them, so either keep editing in KiCad from now on, or change `design.py` /
`gen_*.py` and regenerate: do not mix the two.

## Status

- Schematic: ERC clean (all severities); netlist identical to `design.py` (115 pins).
- Board: **routed with Freerouting** (2026-11-26), 4 layers:
  - 49 vias; tamper mesh line 423 mm (352 of 437 cells);
  - DRC 0 violations, 0 unconnected, 0 footprint/parity errors;
  - Gerber zip produced. **Not reviewed by a person yet** (checklist below).
- No BNO085 reset line: NRST is on the ESP32's EN net (PLAN.md C12). Every pull-up sits at
  its BNO pad; bus lengths: SCK 2.6, MOSI 2.9, INT 3.0, MISO 5.2, WAKE 6.7, CS 7.5 mm, one
  via each. The 32 kHz crystal is pre-routed (XI 4.5, XO 3.8 mm, no vias).
- Track widths are 0.2 mm (some 0.15 mm), power included. Freerouting ignores the 0.4 mm
  power class; with about 0.1 A total (no radio) 0.2 mm on 1 oz copper is plenty.
- USB D+ is 35.7 mm and D− 27.1 mm. At full speed (12 Mbit/s) the mismatch does not matter.
- Size: 31.5 × 15.2 mm (the 2-layer module board with the BNO085 on top was 42.4 mm).

## Build the board files

```
python3 hardware/gen/gen_pro.py
python3 hardware/gen/gen_sch.py
python3 hardware/gen/gen_pcb.py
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
   1. USB D+/D−: short and parallel, from J1 via U2 to U1 pins 27/26 on the −y edge.
   2. 3V3 at 0.4 mm.
   3. The BNO085 bundle from pins 16–24, plus MISO from pin 9.
   4. The crystal: short, with no signals between the crystal pads.
   5. The rest.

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
      The plug body (14.3 mm) is almost the full board width (15.2 mm).
- [ ] ESP32-H2-MINI-1 footprint against datasheet v1.6, Figure 11 (it is the KiCad
      ESP32-C6-MINI-1 land pattern, renamed): pin 1 position, the 3 × 3 ground pad with vias.
- [ ] BNO085 land pattern (KiCad LGA-28: pads extend ~0.1 mm beyond the body, fine for hot air).
- [ ] BNO085 pin 1 orientation on the silkscreen/fab drawing (rotated 180°).
- [ ] LDO input/output capacitors next to U3; 22 µF + 100 nF next to module pin 3 (bottom).
- [ ] Freerouting result: track run of D+/D−, the 3V3 path from U3 to module pin 3 and C3,
      vias next to the module's GND pad, nothing under the antenna.
- [ ] Strapping: IO9 (TP1) pulled up internally, IO8 pulled up by R11, IO25 left open
      (JTAG source strap, ignored while `EFUSE_JTAG_SEL_ENABLE` = 0).
- [ ] Antenna keep-out: no copper under the module antenna (radio is unused, kept for good practice).
- [ ] Test pads reachable after potting/heat-shrink, or drop them for the final enclosure.
- [ ] Tamper mesh on In2: continuous from pin 13 to pin 12, coverage under the BNO085.
- [ ] Crystal load caps (18 pF) per `docs/sensor-wiring.md`.

## Assembly order (hand soldering)

1. Bottom side first with stencil and hotplate: U4 (BNO085), Y1, passives. Inspect.
2. Top side with stencil and hot air (the board now has parts underneath, so no hotplate):
   U2, U3, passives, D1, the module U1 and J1 last.
3. Measure: VBUS–GND, 3V3–GND not shorted; continuity of the mesh between module pins 12
   and 13 (a few ohms) and no contact to GND.
4. First power-up from a current-limited USB port; 3V3 present, LED off.
5. Flash over the USB plug (USB-Serial-JTAG). If the firmware does not respond, hold TP1
   "IO9" to GND while plugging in (ROM download mode). Then run `panicor-provision info`.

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
