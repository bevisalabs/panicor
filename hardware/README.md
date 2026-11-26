# panicor hardware

USB-A stick, 42.4 × 15.2 mm, 2 layers: ESP32-H2-MINI-1-H4S, BNO085 (SPI), AP2112K LDO, USBLC6
ESD. There is no secure element: the device key is a P-256 key in an eFuse block of the
ESP32-H2. Parts: [BOM.md](BOM.md). Sensor binding: [../docs/sensor-wiring.md](../docs/sensor-wiring.md).
Sources and datasheet values: [research.md](research.md).

> **Review before fabrication.** The schematic and the layout are generated and checked by
> ERC, DRC and schematic parity, but they have not been reviewed by a person or built yet.
> Go through the checklist below in KiCad before ordering.

## Layout

```mermaid
flowchart LR
  T["tip: module antenna<br/>(copper keep-out)"] --- M["ESP32-H2-MINI-1<br/>(bottom side: C3 C4 R1 C5,<br/>test pads TP1-TP8)"]
  M --- B["BNO085, 32 kHz crystal,<br/>pull-ups, LED"]
  B --- A["LDO, ESD"]
  A --- J["USB-A plug"]
```

The module is rotated so that its pin row 12–24 faces the BNO085. The GPIOs on that row
(IO22 WAKE, IO11 RST, IO10 INT, IO5 MOSI, IO4 CS, IO12 SCK) are in the same order as the
BNO085 pads, so the bundle routes without crossings. Pins 25–35 (USB D−/D+ on 26/27,
UART0 on 30/31) are on the −y edge, where the ESD chip U2 sits as well. Pins 1–11 (3V3, EN,
IO0 MISO, IO1 BOOTN) are on the +y edge. The pin map is `firmware/main/board.h`.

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

- Schematic: ERC clean (all severities); netlist identical to `design.py` (124 pins).
- Board: **routed with Freerouting** (2026-11-26):
  - 480 track segments, 31 vias;
  - GND routed as tracks plus pours on both layers;
  - DRC 0 violations, 0 unconnected, 0 footprint/parity errors;
  - Gerber zip produced. **Not reviewed by a person yet** (checklist below).
- Track widths are 0.2 mm (some 0.15 mm), power included. Freerouting ignores the 0.4 mm
  power class; with about 0.1 A total (no radio) 0.2 mm on 1 oz copper is plenty.
- USB D+ is 35.7 mm and D− 27.1 mm. At full speed (12 Mbit/s) the mismatch does not matter.
- Size: 42.4 × 15.2 mm (the ESP32-S3-WROOM-1 board was 50.5 × 20 mm); 3 mm were added to
  make it routable on two layers. Further reduction: the bare ESP32-H2FH4S instead of the
  module (needs a 32 MHz crystal and RF pin handling), or 4 layers.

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
   then open the board in KiCad, check the result, and clean up where needed.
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

Upload `fab/panicor-gerber-jlcpcb.zip` to JLCPCB: 2 layers, 1.6 mm, add a stencil (top; the
bottom only carries C3, C4, C5, R1, which are easy to solder with an iron).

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
- [ ] Strapping: IO9 (TP2) pulled up internally, IO8 pulled up by R11, IO25 left open
      (JTAG source strap, ignored while `EFUSE_JTAG_SEL_ENABLE` = 0).
- [ ] Antenna keep-out: no copper under the module antenna (radio is unused, kept for good practice).
- [ ] Test pads reachable after potting/heat-shrink, or drop them for the final enclosure.
- [ ] Crystal load caps (18 pF) per `docs/sensor-wiring.md`.

## Assembly order (hand soldering)

1. Top side with stencil and hot air / hotplate: U4 (BNO085) first, inspect, then U2, U3,
   Y1, passives, D1; the module U1 (pads underneath, hot air) and J1 last.
2. Measure: VBUS–GND, 3V3–GND not shorted; BNO085 pins 3/28 to GND not shorted.
3. Bottom side with an iron: C3, C4, C5, R1.
4. First power-up from a current-limited USB port; 3V3 present, LED off.
5. Flash over the USB plug (USB-Serial-JTAG). If the firmware does not respond, hold TP2
   "IO9" to GND while plugging in (ROM download mode). Then run `panicor-provision info`.
