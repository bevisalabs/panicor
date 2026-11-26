# BNO085 wiring and configuration

How the BNO085 is bound to the SoC: on the panicor PCB and on a devkit with a breakout board.
Pin numbers are BNO085 LGA-28 pins; sources are in `hardware/research.md` section 1. The
firmware side is `firmware/components/bno08x` and `firmware/main/sensor.c`; the pin map is
`firmware/main/board.h`.

> **SoC change.** The SoC moves from the ESP32-S3 to the ESP32-H2 (`PLAN.md`, current task).
> The BNO085 side below does not change. The ESP32 GPIO numbers in the diagram and the pin
> table are those of the current ESP32-S3 PCB, which is replaced in step C6. The H2 devkit
> wiring is in the last section; its GPIO numbers are fixed in step C4.

## Interface choice: SPI

SPI is used rather than I2C or UART:

- 3 MHz SPI with an interrupt line, and no dependence on I2C clock stretching (which the
  BNO08x uses and some I2C masters handle poorly).
- The interrupt (H_INTN) tells the ESP32 exactly when data is ready; a silent sensor is
  detected by the firmware (`sensor_timeout_ms`, reported as SENSOR_FAULT).

```mermaid
flowchart LR
  subgraph ESP["ESP32-S3-WROOM-1"]
    IO10["IO10 FSPICS0"]
    IO11["IO11 FSPID"]
    IO12["IO12 FSPICLK"]
    IO13["IO13 FSPIQ"]
    IO14["IO14"]
    IO21["IO21"]
    IO47["IO47"]
    IO48["IO48"]
  end
  subgraph BNO["BNO085"]
    CS["18 H_CSN"]
    MOSI["17 SA0/H_MOSI"]
    SCK["19 H_SCL/SCK"]
    MISO["20 H_SDA/H_MISO"]
    INT["14 H_INTN"]
    RST["11 NRST"]
    WAKE["6 PS0/WAKE"]
    BOOT["4 BOOTN"]
  end
  IO10 --> CS
  IO11 --> MOSI
  IO12 --> SCK
  MISO --> IO13
  INT --> IO14
  IO21 --> RST
  IO47 --> WAKE
  IO48 --> BOOT
```

## Pin table

| BNO085 pin | Name | Connection | Why |
|---|---|---|---|
| 3 | VDD | 3V3, 100 nF (C6) | sensor supply; VDD must not come up after VDDIO, so both share one rail |
| 28 | VDDIO | 3V3, 100 nF (C7) | core and I/O supply |
| 2, 25 | GND | GND | |
| 9 | CAP | 100 nF to GND (C8) | internal regulator |
| 5 | PS1 | 3V3 | protocol select: PS1 = PS0 = 1 → SPI |
| 6 | PS0/WAKE | IO47, 10 kΩ pull-up (R8) | must be high from before reset until the first H_INTN (SPI strap); afterwards active-low WAKE |
| 4 | BOOTN | IO48, 10 kΩ pull-up (R2) | high = normal boot; IO48 allows a later DFU (firmware update of the BNO) |
| 11 | NRST | IO21, 10 kΩ pull-up (R10) | the firmware resets the sensor at every session start |
| 14 | H_INTN | IO14 (internal pull-up enabled) | data ready / WAKE acknowledge, active low |
| 18 | H_CSN | IO10, 10 kΩ pull-up (R9) | chip select; idle high while the ESP32 boots |
| 19 | H_SCL/SCK | IO12 | SPI clock |
| 17 | SA0/H_MOSI | IO11 | SPI MOSI |
| 20 | H_SDA/H_MISO | IO13 | SPI MISO |
| 15, 16 | ENV_SCL, ENV_SDA | 2.2 kΩ to 3V3 (R3, R4) | unused auxiliary I2C master; must be pulled up anyway, the firmware probes it at reset (datasheet note 7) |
| 10 | CLKSEL0 | GND | crystal mode |
| 26, 27 | XOUT32, XIN32 | 32.768 kHz crystal Y1 (12.5 pF, ≤ 50 ppm), 18 pF to GND each (C9, C10) | see "Crystal" below |
| 1, 7, 8, 12, 13, 21–24 | RESV_NC | not connected | |

On the ESP32-S3, IO10–IO13 are the FSPI IO_MUX pins of SPI2, so the SPI signals bypass the
GPIO matrix. On the ESP32-H2 the signals go through the GPIO matrix, which is fine at 3 MHz.

### Crystal

CEVA recommends a 32.768 kHz crystal with 12.5 pF load and ≤ 50 ppm; the reference schematic
shows 22 pF load capacitors. With C = 2·(C_L − C_stray) and 2–3 pF stray capacitance, 12.5 pF
gives 18–20 pF, so the board uses 18 pF C0G. If the sensor reports clock problems, try 22 pF.

## SPI protocol details used by the firmware

| Item | Value |
|---|---|
| SPI mode | 3 (CPOL = 1, CPHA = 1), MSB first, 3 MHz maximum |
| Chip select | driven manually: one transaction = 4-byte SHTP header, then the rest |
| Reading | wait for H_INTN low, assert CS, read the header (length), read the cargo, release CS |
| Writing | pull WAKE low, wait for H_INTN, assert CS, release WAKE, full-duplex write + read |
| Reset | NRST low 10 ms, then wait for "reset complete" on channel 1 (about 94 ms) |
| Identification | Product ID request 0xF9, response 0xF8 (logged) |

Reports enabled at `sensor_rate_hz` (CONFIG from the host), mag at most 100 Hz:

| Report | ID | Used for |
|---|---|---|
| Gyroscope calibrated | 0x02 | gyro threshold; each gyro report is one detection sample |
| Linear acceleration | 0x04 | accel threshold (gravity removed) |
| Gravity | 0x06 | tilt threshold (angle against the baseline gravity vector) |
| Rotation vector | 0x05 | orientation threshold (magnetometer-referenced, so a rotation about the vertical axis is seen too) |
| Magnetic field calibrated | 0x03 | telemetry only |

Faults that latch SENSOR_FAULT (and thereby power off the host while armed):
no gyro sample for `sensor_timeout_ms`, an unsolicited "reset complete" (the sensor rebooted),
an SPI error, or an unparsable report.

## Mounting and axes

Detection uses only magnitudes and angles relative to the baseline taken at arming, so the
mounting orientation does not matter. The axes in telemetry are the BNO085 body axes (pin 1
marks the corner, see the datasheet figure "Axis orientation"); on the PCB the sensor is
rotated 180° in the board plane.

Mechanical notes:

- The sensor must move with the computer. The dongle plugs straight into a USB-A port; a USB
  extension cable defeats tilt and orientation detection (the cable can be moved without
  moving the machine) and must not be used.
- Magnetic orientation drifts near speakers, magnets and large steel parts. If false
  triggers happen, raise `orientation_mdeg` or disable it (0) and rely on gyro, accel and tilt.
- Hand assembly: the LGA has no visible joints. Use the stencil, hot air or a hotplate (MSL 1,
  260 °C peak), and check for shorts between the 0.5 mm pads with a meter (VDD/VDDIO to GND,
  SPI lines to each other) before the first power-up.

## Devkit setup (before the PCB exists): ESP32-H2

Ulegqin ESP32-H2 board (ESP32-H2FH4S) plus the Ulegqin BNO085 breakout. Map the breakout pins
by function, because the labels differ between breakouts.

The breakout must expose these pins:
- the four SPI lines: SCK shares a pad with SCL, MISO with SDA, and MOSI with the address pin
  (SA0/DI);
- CS, INT, RST and PS0/WAKE;
- a way to set PS1 high: a pin or a solder jumper.

**Check these on the breakout before wiring; cheap clones sometimes only route I2C.**

| Breakout | H2 board | Note |
|---|---|---|
| VIN / 3V3 | 3V3 | |
| GND | GND | |
| SCL / SCK | `BOARD_BNO_SCK` | |
| SDA / MISO / PO | `BOARD_BNO_MISO` | |
| DI / SA0 / MOSI | `BOARD_BNO_MOSI` | |
| CS | `BOARD_BNO_CS` | 10 kΩ to 3V3 if the breakout has none (idle high while the H2 boots) |
| INT | `BOARD_BNO_INT` | |
| RST | `BOARD_BNO_RST` | |
| P0 / PS0 / WAKE | `BOARD_BNO_WAKE` | add 10 kΩ to 3V3 if the breakout has none |
| P1 / PS1 | 3V3 | or close the breakout's PS1 solder jumper |
| BT / BOOTN | `BOARD_BNO_BOOTN` | optional (breakouts pull it up) |

The `BOARD_*` names are the macros in `firmware/main/board.h`. Their H2 GPIO numbers are set in
step C4, once the board's pinout (silkscreen or vendor diagram) is known. The constraints for
choosing them (VERIFY against the ESP32-H2 datasheet):

- avoid the strapping pins GPIO2, GPIO3, GPIO8, GPIO9 and GPIO25;
- GPIO26/27 are USB D−/D+ (USB-Serial-JTAG, the panicor link);
- GPIO23/24 are UART0 RX/TX (console);
- the pins of the in-package flash are not available on the ESP32-H2FH4S;
- many H2 boards wire an LED to a strapping pin. Keep it there only as the status LED, never
  for a BNO085 signal.

Notes:

- The board's USB connector is the H2's USB-Serial-JTAG. It carries the panicor protocol, and
  flashing and the console also use it during development. Opening the port must not toggle
  DTR/RTS in a way that resets the chip (`PLAN.md` C0c).
- With the eFuse ECDSA backend, the first enrolment burns the device key
  (`enroll --burn-ecdsa-key`, `docs/hardening.md`). For work that does not need it, build the
  software-key variant.
- The ESP32-C6 board can be wired the same way (its own GPIO constraints apply) to test USB,
  SPI and TLS with the software key.
