# panicor hardware

USB-A stick, 50.5 × 20 mm, 2 layers: ESP32-S3-WROOM-1-N8, BNO085 (SPI), ATECC608B-TNGTLSS,
AP2112K LDO, USBLC6 ESD. Parts: [BOM.md](BOM.md). Sensor binding:
[../docs/sensor-wiring.md](../docs/sensor-wiring.md). Sources and datasheet values:
[research.md](research.md).

> **Review before fabrication.** The schematic and the layout are generated and checked by
> ERC, DRC and schematic parity, but they have not been reviewed by a person or built yet.
> Go through the checklist below in KiCad before ordering.

## Layout

```mermaid
flowchart LR
  T["tip: module antenna<br/>(copper keep-out)"] --- M["ESP32-S3-WROOM-1<br/>(bottom side: C3 C4 R1 C5,<br/>test pads TP1-TP8)"]
  M --- B["BNO085, 32 kHz crystal,<br/>pull-ups, LED"]
  B --- A["LDO, ESD,<br/>ATECC608B"]
  A --- J["USB-A plug"]
```

The module is rotated so that its pin row 15–26 (IO10–IO13 SPI, IO14, IO21, IO47, IO48)
faces the BNO085. The pin map is `firmware/main/board.h`; `firmware/sdkconfig.defaults` holds
the ATECC608B pins and the firmware refuses to build if they disagree.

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
| `lib/panicor.pretty` | footprints copied from kicad-footprints 10.0.8 (see `lib/LICENSE.md`) |

The generated KiCad files can be opened and edited in KiCad directly. Regenerating
overwrites them, so either keep editing in KiCad from now on, or change `design.py` /
`gen_*.py` and regenerate: do not mix the two.

## Status

- Schematic: ERC clean (all severities); netlist identical to `design.py`.
- Board: placed, outline, GND pours, keep-out; DRC 0 violations, 0 parity issues;
  **not routed** (63 connections open). Gerbers are only produced from a routed board.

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
   USB D+/D− (short, parallel, from J1 via U2 to U1 pins 13/14, through vias to the bottom
   along the module edge), 3V3 (0.4 mm), the BNO085 SPI bundle, the crystal (short, no
   signals between the crystal pads), then the rest. Refill zones (`B`).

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
- [ ] BNO085 land pattern (KiCad LGA-28: pads extend ~0.1 mm beyond the body, fine for hot air).
- [ ] BNO085 pin 1 orientation on the silkscreen/fab drawing (rotated 180°).
- [ ] ATECC608B pin 1 orientation; I2C address 0x35 (TNGTLS) matches `CONFIG_ATCA_I2C_ADDRESS=0x6A`.
- [ ] LDO input/output capacitors next to U3, 22 µF + 100 nF next to module pin 2 (bottom).
- [ ] Antenna keep-out: no copper under the module antenna (radio is unused, kept for good practice).
- [ ] Test pads reachable after potting/heat-shrink, or drop them for the final enclosure.
- [ ] Crystal load caps (18 pF) per `docs/sensor-wiring.md`.

## Assembly order (hand soldering)

1. Top side with stencil and hot air / hotplate: U4 (BNO085) first, inspect, then U2, U3,
   U5, Y1, passives, D1; the module U1 and J1 last (largest thermal mass).
2. Measure: VBUS–GND, 3V3–GND not shorted; BNO085 pins 3/28 to GND not shorted.
3. Bottom side with an iron: C3, C4, C5, R1.
4. First power-up from a current-limited USB port; 3V3 present, LED off.
5. Flash (hold TP2 "IO0" to GND while plugging in), then `panicor-provision info`.
