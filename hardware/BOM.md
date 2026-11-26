# Bill of materials (one board)

Generated data: `hardware/gen/design.py` (the CSV export is `fab/panicor-bom.csv`).
LCSC numbers marked "verify" were not checked against the LCSC catalogue; any part with the
listed specification fits. Buy a few spare passives; 0402 parts get lost.

| Ref | Qty | Part | Spec | LCSC | Notes |
|---|---|---|---|---|---|
| U1 | 1 | Espressif ESP32-H2-MINI-1-H4S | ESP32-H2FH4S, 4 MB flash in package, 32 MHz crystal and PCB antenna on the module, 13.2 × 16.6 mm | – (verify) | pads underneath: hot air or hotplate. The MINI-1U variant (external antenna connector) also fits the footprint |
| U4 | 1 | CEVA BNO085 | 9-axis IMU with fusion, LGA-28 | C5189642 | |
| U3 | 1 | Diodes AP2112K-3.3TRG1 | 3.3 V 600 mA LDO, SOT-23-5 | C51118 | |
| U2 | 1 | ST USBLC6-2SC6 | USB ESD, SOT-23-6 | C7519 | |
| J1 | 1 | CNC Tech 1001-011-01101 | USB-A plug, SMD | C2943127 | |
| Y1 | 1 | Epson FC-135 (Q13FC13500004) | 32.768 kHz, 12.5 pF, ±20 ppm, 3215 | C32346 | BNO085 clock |
| C3 | 1 | Capacitor | 22 µF 6.3 V X5R 0805 | C45783 (verify) | bottom side |
| C1, C2, C5 | 3 | Capacitor | 1 µF 10 V X5R 0402 | C52923 (verify) | C5 bottom side |
| C4, C6, C7, C8 | 4 | Capacitor | 100 nF 16 V X7R 0402 | C1525 | C4 bottom side |
| C9, C10 | 2 | Capacitor | 18 pF 50 V C0G 0402 | C1549 (verify) | crystal load, see docs/sensor-wiring.md |
| R1, R2, R8, R9, R10, R11 | 6 | Resistor | 10 kΩ 1 % 0402 | C25744 | R1 bottom side; R11 = IO8 strap pull-up |
| R3, R4 | 2 | Resistor | 2.2 kΩ 1 % 0402 | C25879 (verify) | |
| R7 | 1 | Resistor | 1 kΩ 1 % 0402 | C11702 (verify) | |
| D1 | 1 | LED red 0603 | | C2286 | lit while a session is active |

Not populated: TP1–TP8 are bare pads on the bottom side (EN, IO9 boot, TXD0, RXD0, TAMPER,
2× GND, 3V3).

No secure element: the device key lives in an eFuse key block of the ESP32-H2.

PCB: JLCPCB, 2 layers, 1.6 mm FR-4, 1 oz, HASL lead-free or ENIG (ENIG is flatter for the LGA
and the module pads), any colour; stencil for the top side (and optionally the bottom: only
C3, C4, C5, R1).
