# BNO085 wiring and configuration

How the BNO085 is bound to the SoC: on the panicor PCB and on a devkit with a breakout board.
Pin numbers are BNO085 LGA-28 pins; sources are in `hardware/research.md` section 1. The
firmware side is `firmware/components/bno08x` and `firmware/main/sensor.c`; the pin map is
`firmware/main/board.h`.

SoC: ESP32-C5 (devkit: ESP32-C5HF4 board) or ESP32-H2 (PCB: ESP32-H2-MINI-1-H4S; devkit:
ESP32-H2FH4S board). The ESP32-C6 fallback
uses other GPIOs, see the end of this document.

## Interface choice: SPI

SPI is used rather than I2C or UART:

- 3 MHz SPI with an interrupt line, and no dependence on I2C clock stretching (which the
  BNO08x uses and some I2C masters handle poorly).
- The interrupt (H_INTN) tells the ESP32 exactly when data is ready; a silent sensor is
  detected by the firmware (`sensor_timeout_ms`, reported as SENSOR_FAULT).

```mermaid
flowchart LR
  subgraph ESP["ESP32-H2"]
    IO4["IO4"]
    IO5["IO5"]
    IO12["IO12"]
    IO0["IO0"]
    IO10["IO10"]
    EN["EN (chip reset)"]
    IO23["IO23"]
  end
  subgraph BNO["BNO085"]
    CS["18 H_CSN"]
    MOSI["17 SA0/H_MOSI"]
    SCK["19 H_SCL/SCK"]
    MISO["20 H_SDA/H_MISO"]
    INT["14 H_INTN"]
    RST["11 NRST"]
    WAKE["6 PS0/WAKE"]
  end
  IO4 --> CS
  IO5 --> MOSI
  IO12 --> SCK
  MISO --> IO0
  INT --> IO10
  EN --- RST
  IO23 --> WAKE
```

## Pin table

| BNO085 pin | Name | Connection | Why |
|---|---|---|---|
| 3 | VDD | 3V3, 100 nF (C6) | sensor supply; VDD must not come up after VDDIO, so both share one rail |
| 28 | VDDIO | 3V3, 100 nF (C7) | core and I/O supply |
| 2, 25 | GND | GND | |
| 9 | CAP | 100 nF to GND (C8) | internal regulator |
| 5 | PS1 | 3V3 | protocol select: PS1 = PS0 = 1 → SPI |
| 6 | PS0/WAKE | IO23, 10 kΩ pull-up (R8) at the pad | must be high from before reset until the first H_INTN (SPI strap); afterwards active-low WAKE |
| 4 | BOOTN | 10 kΩ pull-up (R2) only | high = normal boot; no link to the ESP32 (no BNO firmware update, one bus line less to tamper with) |
| 11 | NRST | ESP32 EN net (reset RC R1/C5) | no GPIO: BNO085 and ESP32 reset together at power-up. Holding NRST low to switch the sensor off (and take over its bus) resets the ESP32 as well. The firmware resets the sensor by command at every session start |
| 14 | H_INTN | IO10 (internal pull-up enabled) | data ready / WAKE acknowledge, active low |
| 18 | H_CSN | IO4, 10 kΩ pull-up (R9) | chip select; idle high while the ESP32 boots |
| 19 | H_SCL/SCK | IO12 | SPI clock |
| 17 | SA0/H_MOSI | IO5 | SPI MOSI |
| 20 | H_SDA/H_MISO | IO0 | SPI MISO |
| 15, 16 | ENV_SCL, ENV_SDA | 2.2 kΩ to 3V3 (R3, R4) | unused auxiliary I2C master; must be pulled up anyway, the firmware probes it at reset (datasheet note 7) |
| 10 | CLKSEL0 | GND | crystal mode |
| 26, 27 | XOUT32, XIN32 | 32.768 kHz crystal Y1 (12.5 pF, ≤ 50 ppm), 18 pF to GND each (C9, C10) | see "Crystal" below |
| 1, 7, 8, 12, 13, 21–24 | RESV_NC | not connected | |

The ESP32-H2 GPIOs are chosen so that the module's pin order (MINI-1 pins 16–24) matches the
BNO085 pad order, which makes the two-layer board routable without crossings. SPI therefore
uses the GPIO matrix (IO0 and IO5 happen to be the IO_MUX MISO/MOSI pins); 3 MHz is far
below its limit.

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
| Reset | PCB: drain pending packets, SHTP reset command (channel 1, cmd 1), wait for "reset complete" on channel 1. C6 devkit with a RST GPIO: NRST low 10 ms instead |
| Between sessions | PCB: SHTP sleep command (channel 1, cmd 3); with a RST GPIO: NRST held low |
| Identification | Product ID request 0xF9, response 0xF8 (logged, incl. the reset cause: expected "internal" after the command reset, VERIFY on the devkit) |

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
- `mag_delta_cut` (default 10 µT) compares the uncalibrated magnetic field vector with the
  baseline: it is what catches sliding the machine without rotating it. A phone, a magnet or
  a running motor close to the dongle can trigger it; tune with the telemetry CSV
  (`mag_delta_max_cut`) and raise it, or set 0 to disable it.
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
| SCL / SCK | GPIO12 | |
| SDA / MISO / PO | GPIO0 | |
| DI / SA0 / MOSI | GPIO5 | |
| CS | GPIO4 | 10 kΩ to 3V3 if the breakout has none (idle high while the H2 boots) |
| INT | GPIO10 | |
| RST | GPIO11 | devkit only, build with `sdkconfig.defaults.devkit-h2` (see below); the PCB has NRST on EN |
| P0 / PS0 / WAKE | GPIO23 | add 10 kΩ to 3V3 if the breakout has none |
| P1 / PS1 | 3V3 | or close the breakout's PS1 solder jumper |
| BT / BOOTN | not connected | breakouts pull it up |
| (status LED) | GPIO1 | optional LED + 1 kΩ to GND; the board's own LED is not used |
| (tamper mesh) | GPIO13 – GPIO14 | **a wire between the two pins** stands in for the PCB mesh |

**Tamper mesh on the devkit:** the firmware checks the mesh from the first boot on
(`CONFIG_PANICOR_TAMPER_MESH`). Without the GPIO13–GPIO14 wire it detects an open mesh,
stores the tamper flag in NVS for good and refuses every session (STATUS "tampered"). Only
erasing NVS clears it, e.g. `idf.py erase-flash`, which also removes the provisioning. Pulling
the wire while a session runs tests the detection for real.

**PS0 pull-down on the breakout:** many breakouts pull PS0 (and PS1) down so they default to
I2C. The BNO085 samples PS0/PS1 only when it leaves reset, which at power-up happens before
the ESP32 drives WAKE, so the sensor starts in UART mode and never asserts INT for SPI
(`sensor: standby: ESP_ERR_TIMEOUT` in the log). An extra pull-up only reaches mid-rail against
the pull-down. Wire RST to GPIO11 and build with the devkit defaults: the firmware then drives
PS0 high and pulses NRST itself, and holds NRST low between sessions.
```
idf.py -B build-devkit-h2 -D IDF_TARGET=esp32h2 -D SDKCONFIG=build-devkit-h2/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.defaults.swkey;sdkconfig.defaults.devkit-h2" build
```
With the reset line, CS and PS0 need no pull-ups either. This differs from the PCB on purpose
(PCB: NRST on EN, R8 pull-up on PS0); `board.h` keeps the PCB map unless the option is set.

Apart from RST, these are the same GPIOs as on the PCB (`firmware/main/board.h`). If the Ulegqin board does
not break out one of them, change `board.h` and `hardware/gen/design.py` together.

Pins kept free on the ESP32-H2:
- strapping pins GPIO8, GPIO9 (boot mode) and GPIO25 (JTAG source);
- GPIO2/GPIO3 (JTAG MTMS/MTDO);
- GPIO26/27 (USB D−/D+, the panicor link);
- GPIO24 (UART0 TX, console output; GPIO23 = UART0 RX is WAKE, the console takes no input);
- GPIO15–21 (in-package flash).

Notes:

- The board's USB connector is the H2's USB-Serial-JTAG. It carries the panicor protocol, and
  flashing and the console also use it during development. Opening the port must not toggle
  DTR/RTS in a way that resets the chip (`PLAN.md` C0c).
- With the eFuse ECDSA backend, the first enrolment burns the device key
  (`enroll --burn-ecdsa-key`, `docs/hardening.md`). For work that does not need it, build
  the software-key variant (`sdkconfig.defaults.swkey`).

## Devkit setup: ESP32-C5

ESP32-C5HF4 board (pins 5V, GND, 3V3, IO1–IO10, RX = IO12, TX = IO11, IO15) plus the same
BNO085 breakout (PLAN.md C40, `board.h` C5 block). The C5 has the eFuse ECDSA key like the H2,
and it can read the public key back from the hardware.

| Breakout | C5 board | Note |
|---|---|---|
| VIN / 3V3 | 3V3 | not 5V |
| GND | GND | |
| SCL / SCK | IO6 | SPI2 IO_MUX CLK |
| DI / SA0 / MOSI | IO1 | |
| SDA / MISO | IO8 | |
| CS | IO10 | SPI2 IO_MUX CS |
| INT | IO9 | |
| RST | IO15 | `CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO=15` (sdkconfig.defaults.devkit-c5) |
| P0 / PS0 / WAKE | RX (IO12) | the console takes no input |
| P1 / PS1 | 3V3 | or the breakout's PS1 solder jumper |
| BT / BOOTN | not connected | |
| (tamper mesh) | IO4 – IO5 | **a wire between the two pins** (LP GPIOs, for an LP-core check later) |
| (console) | TX (IO11) | optional, USB-serial adapter |

Kept free: strapping IO2 (also selects the crystal frequency), IO3, IO7 (and IO27/IO28, not on
the board); IO13/IO14 (USB D−/D+). No status LED (no free pin).
```
idf.py -B build-devkit-c5 -D IDF_TARGET=esp32c5 -D SDKCONFIG=build-devkit-c5/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.defaults.swkey;sdkconfig.defaults.devkit-c5" build
```
Without `sdkconfig.defaults.swkey` the build uses the eFuse key (`enroll --burn-ecdsa-key`).
The board file names its board: building it for the other chip stops with an error.

## ESP32-C6 fallback (devkit only)

Build with `idf.py -B build-c6 -D SDKCONFIG=build-c6/sdkconfig -D IDF_TARGET=esp32c6 build`.
It uses the software key (the C6 has no ECDSA peripheral). The pins come from the C6 block of
`board.h` (VERIFY against the board):

| Breakout | C6 board |
|---|---|
| SCL / SCK | GPIO6 |
| SDA / MISO | GPIO2 |
| DI / MOSI | GPIO7 |
| CS | GPIO18 |
| INT | GPIO19 |
| RST | GPIO20 |
| P0 / PS0 / WAKE | GPIO21 |
| BT / BOOTN | GPIO22 |
| (status LED) | GPIO23 |

Pins kept free on the ESP32-C6:
- strapping pins GPIO4, GPIO5, GPIO8, GPIO9 and GPIO15;
- USB GPIO12/13;
- UART0 GPIO16/17;
- in-package flash GPIO24–30.
