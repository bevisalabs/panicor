# Hardware research – USB-A stick (BNO085 + SoC)

> **SoC change (2026-12-04, PLAN.md C42/C43).** The board uses the ESP32-C5-MINI-1U-N4
> (ESP32-C5HF4) without a secure element; the ESP32-H2 is dropped (its board is in the git
> history). The BNO085, USB, power and fabrication sections stay valid. The ESP32-S3-WROOM-1
> and ATECC608B sections describe an earlier design and are kept as background only. The
> ESP32-C5 facts used for the board are in section 0 below.

## 0. ESP32-C5 module (ESP32-C5-MINI-1 & MINI-1U Datasheet v1.4, 2026-09-14)

Sources (read 2026-12-04):

| Key | Document | URL |
|---|---|---|
| [C5-MINI] | ESP32-C5-MINI-1 & MINI-1U Datasheet v1.4 | https://documentation.espressif.com/esp32-c5-mini-1_mini-1u_datasheet_en.pdf |
| [C5-DS] | ESP32-C5 Series Datasheet v1.5 | https://documentation.espressif.com/esp32-c5_datasheet_en.pdf |
| [C5-PCN] | PCN20251201 "Upgrade of ESP32-C5 Series Products" (issued 2026-02-27) | https://documentation.espressif.com/PCN20251201_Upgrade_of_ESP32-C5_Series_Products.pdf |
| [ESP-KICAD] | Espressif KiCad library, `footprints/Espressif.pretty/ESP32-C5-MINI-1U.kicad_mod` (CC-BY-SA 4.0 + design exception) | https://github.com/espressif/kicad-libraries |

### 0.1 Choice

| Option | Size | Flash | Antenna | Notes |
|---|---|---|---|---|
| **ESP32-C5-MINI-1U-N4** (chosen) | 15.4 × 15.4 × 2.4 mm | 4 MB in the ESP32-C5HF4 package | connector on the module | smallest module; no PCB antenna, so no copper keep-out: the whole bottom under it and the inner layers carry the BNO085 and the tamper mesh [C5-MINI Table 1-2, §10.1] |
| ESP32-C5-MINI-1-N4 | 15.4 × 21.3 × 2.4 mm | same chip | PCB antenna (5.85 mm) | same pads and pin numbers; 5.9 mm longer plus the antenna keep-out [C5-MINI Table 1-1, Fig. 10-1] |
| ESP32-C5-WROOM-1(U)-N4 | WROOM class, larger | same chip | | not considered further |
| Bare ESP32-C5HF4 | QFN48 6 × 6 mm | 4 MB in package | none needed (radio unused) | needs a 48 MHz crystal, decoupling for VDDA1–8 and VDDPST1–3, the 0.4 mm-pitch QFN; estimated about 0.8 mm narrower (15.2 mm, the plug body is 14.3 mm) and about the same length (derived). The H2 bare-chip board (branch `h2-bare-chip`, 32.5 mm) came out longer than the H2 module board (31.5 mm). [C5-DS Fig. 2-2, Table 2-1, §7] |

Derived decision: the MINI-1U. The bare chip saves at most ~5 % of the board area, adds about a
dozen parts, a 48 MHz crystal layout and RF-pin handling, and loses Espressif's tested module.
Both use the same ESP32-C5HF4 die/package, so Espressif's hardware countermeasure for AR2026-001
(flash in the package, no external flash pins since the v1.2 pin layout [C5-PCN §3 2)]) holds
for the module as well.

Radio: never enabled (firmware). The MINI-1U's antenna connector and pin 49 (ANT2) stay
unconnected; the datasheet warns only for operation with RF enabled [C5-MINI §10.2 note].

### 0.2 Facts used for the board

| Item | Value | Where |
|---|---|---|
| Chip revision | v1.2 from PCN20251201: proposed change date 2026-04-30, first shipment 2026-05-30; HUK recovery retry in ROM, ESP32-C5HF4 flash bonded inside the package (pins 26–32 NC). Identification: eFuse, the module shield marking's specification code, or the PW number on the box. The MINI-1U appears in the datasheet from v1.2 (2026-03-11), after the PCN; check the marking when ordering (release firmware requires v1.2+) | [C5-PCN] §1, §3, §4; [C5-MINI] revision history |
| Module pins (MINI-1U) | 1, 2, 42, 43, 46–48, 50–65 GND (61 = EPAD); 3 3V3; 4 IO28; 6 IO2 (MTMS); 7 IO3 (MTDI); 8 IO4 (MTCK, LP_GPIO4); 9 IO5 (MTDO, LP_GPIO5); 10 IO6 (LP_GPIO6, FSPICLK); 16 IO0 (XTAL_32K_P); 17 IO1 (XTAL_32K_N); 19 IO7; 20 IO8; 21 IO9; 22 IO10 (FSPICS0); 23 IO13 (USB_D−); 24 IO14 (USB_D+); 26 IO15 (GPIO only without PSRAM: N4); 31 IO23; 32 IO24; 33 IO25; 34 IO26; 35 IO27; 39 TX0 (IO11); 40 RX0 (IO12); 45 EN; 49 ANT2; 5, 11–15, 18, 25, 27–30, 36–38, 41, 44 NC | [C5-MINI] Table 3-2, Fig. 3-2 |
| Land pattern | 60 × 0.4 × 0.8 mm edge pads, 0.85 mm pitch, rows 14 mm apart (centre to centre), 4 × 0.8 mm corner pads, 3 × 3 ground pad of 1.2 mm squares at 1.65 mm pitch | [C5-MINI] Fig. 11-2; [ESP-KICAD] footprint (same numbers) |
| Strapping | GPIO26/27/28 boot mode (SPI boot = GPIO28 high; GPIO28 low and GPIO27 high = joint download mode 0 with USB-Serial-JTAG); GPIO27 also UART0 ROM printing; GPIO25 + MTDI (GPIO3) SDIO edge; GPIO7 JTAG source (no internal pull, used only with EFUSE_JTAG_SEL_ENABLE); defaults: GPIO27/28 pull-up, GPIO25/26/7/MTMS/MTDI floating. Hold time 3 ms after CHIP_PU | [C5-MINI] §4, Tables 4-1 … 4-7; [C5-DS] §3 (strapping list GPIO2, 3, 7, 25, 26, 27, 28) |
| Crystal selection strap | removed from the chip datasheet by an early revision ("Removed content related to crystal frequency selection"); the module has a 48 MHz crystal. GPIO2 stays unused anyway (strapping list) | [C5-DS] revision history |
| EN | RC delay recommended, usually R = 10 kΩ, C = 1 µF; t_RST ≥ 50 µs | [C5-MINI] §9 notes, Table 4-8 |
| Decoupling | 22 µF + 0.1 µF at 3V3 (peripheral schematic C1/C2) | [C5-MINI] Fig. 9-2 |
| Supply | 3.0–3.6 V; "current delivered by external power supply" ≥ 0.6 A (RF peaks); without radio: 8–43 mA typ. in modem-sleep (40–240 MHz, peripheral clocks off/on), flash access higher | [C5-MINI] Tables 6-2, 6-8 |
| Assembly | MSL 3 (solder within 168 h at 25 ± 5 °C, 60 %RH after opening), **single reflow** of the module, peak 235–250 °C | [C5-MINI] §12 |
| SPI | GPIO matrix for all BNO085 lines (3 MHz, far below its limit) | derived |

Derived (LDO): the AP2112K (600 mA) matches the 0.6 A supply rating, which covers RF transmit
peaks. With the radio never started the module draws < 50 mA; BNO085 and LED add ~15 mA.

Compiled 2026-11-15. Every row gives a source. "UNVERIFIED" means no primary source confirmed it. "Derived" means my calculation or reading of a drawing, not a value the source states.

## Sources (short keys used below)

| Key | Document | URL |
|---|---|---|
| [BNO-DS] | CEVA BNO08X Data Sheet 1000-3927 **v1.17** (July 2023) | https://www.ceva-ip.com/wp-content/uploads/BNO080_085-Datasheet.pdf |
| [SH2] | CEVA SH-2 Reference Manual 1000-3625 **v1.9** | https://www.ceva-ip.com/wp-content/uploads/SH-2-Reference-Manual.pdf |
| [SHTP] | CEVA Sensor Hub Transport Protocol 1000-3535 **v1.10** | https://core-electronics.com.au/attachments/localcontent/Sensor-Hub-Transport-Protocol_28557225508.pdf |
| [ESP-DS] | Espressif ESP32-S3-WROOM-1 & WROOM-1U Datasheet **v1.8** | https://www.espressif.com/sites/default/files/documentation/esp32-s3-wroom-1_wroom-1u_datasheet_en.pdf |
| [ECC-SUM] | Microchip ATECC608B Summary Data Sheet DS40002239B | https://ww1.microchip.com/downloads/aemDocuments/documents/SCBU/ProductDocuments/DataSheets/ATECC608B-CryptoAuthentication-Device-Summary-Data-Sheet-DS40002239B.pdf |
| [TNG] | Microchip ATECC608B-TNGTLS Data Sheet (onlinedocs) | https://onlinedocs.microchip.com/oxy/GUID-59F7F830-64CA-4EE1-A21D-C5745DEC9509-en-US-2/GUID-70A61200-E33C-4789-9D7E-E7BFC72C93CF.html |
| [TFLX] | Microchip ATECC608B-TFLXTLS Data Sheet (onlinedocs) | https://onlinedocs.microchip.com/g/GUID-8F01540E-14A9-479E-9D27-FFFB14DE474E |
| [ESP-CAL] | espressif/esp-cryptoauthlib (master) Kconfig, README, utility README | https://github.com/espressif/esp-cryptoauthlib/blob/master/Kconfig |
| [KICAD-FP] | kicad-footprints, tag **9.0.9** | https://gitlab.com/kicad/libraries/kicad-footprints/-/tree/9.0.9 |
| [KICAD-SYM] | kicad-symbols, tag **9.0.9** | https://gitlab.com/kicad/libraries/kicad-symbols/-/tree/9.0.9 |
| [USB20] | USB 2.0 Specification (usb_20.pdf in usb_20_20250603.zip), Fig. 6-7 and 6-9 | https://www.usb.org/document-library/usb-20-specification |
| [JLC-CAP] | JLCPCB PCB capabilities | https://jlcpcb.com/capabilities/pcb-capabilities |
| [JLC-THK] | JLCPCB PCB thickness | https://jlcpcb.com/resources/pcb-thickness |
| [JLC-KICAD] | JLCPCB "How to generate Gerber and Drill files in KiCad 9" | https://jlcpcb.com/help/article/how-to-generate-gerber-and-drill-files-in-kicad-9 |
| [JLC-GF] | JLCPCB gold fingers help | https://jlcpcb.com/help/article/jlcpcb-gold-fingers |

---

## 1. BNO085 (LGA-28, 5.2 × 3.8 × 1.1 mm)

### 1.1 Pin table [BNO-DS §1.2.1, Fig. 1-6]

| Pin | Name | Mode | Function (datasheet) | Use with SPI |
|---|---|---|---|---|
| 1 | RESV_NC | NC | Reserved. No connect. | NC |
| 2 | GND | – | Ground | GND |
| 3 | VDD | Supply | Sensor supply, 2.4–3.6 V | 3V3 |
| 4 | BOOTN | In | Bootloader mode select (sampled at reset; 0 = bootloader) | 10 k pull-up to VDDIO; DFU needs it on a host GPIO |
| 5 | PS1 | In | Protocol select 1 | High (may be tied to VDDIO) |
| 6 | PS0/WAKE | In | Protocol select 0; WAKE in SPI mode after reset (active low) | Host GPIO, held **high** through reset |
| 7 | RESV_NC | "Input" | Reserved. No connect. | NC |
| 8 | RESV_NC | NC | Reserved. No connect. | NC |
| 9 | CAP | – | External capacitor, 100 nF to GND | 100 nF to GND |
| 10 | CLKSEL0 | In | Clock source select, internal pull-down | 0/open for crystal |
| 11 | NRST | In | Active-low reset | Host GPIO or board reset |
| 12 | RESV_NC | NC | Reserved. No connect. | NC |
| 13 | RESV_NC | NC | Reserved. No connect. | NC |
| 14 | H_INTN | Out | Interrupt to host, active low | Host GPIO (wake-capable) |
| 15 | ENV_SCL | Bidir | Environmental-sensor I2C clock (BNO is the master) | Pull-up (see 1.4) |
| 16 | ENV_SDA | Bidir | Environmental-sensor I2C data | Pull-up (see 1.4) |
| 17 | SA0/H_MOSI | In | I2C address LSB; SPI MOSI | MOSI |
| 18 | H_CSN | In | SPI chip select, active low | CS |
| 19 | H_SCL/SCK/RX | Bidir | I2C SCL / SPI SCK / UART RX | SCK |
| 20 | H_SDA/H_MISO/TX | Bidir | I2C SDA / SPI MISO / UART TX | MISO |
| 21–24 | RESV_NC | NC | Reserved. No connect. | NC |
| 25 | GND | – | Ground (shown as "GNDIO" in reference schematics) | GND |
| 26 | XOUT32/CLKSEL1 | Out | 32 kHz crystal out / clock select 1, internal pull-down | Crystal |
| 27 | XIN32 | In | 32 kHz crystal in / external clock in | Crystal |
| 28 | VDDIO | Supply | Core + I/O supply (pin table: 1.65–3.6 V; §6.2: 1.7–3.6 V) | 3V3 |

### 1.2 Protocol selection [BNO-DS §1.2, Fig. 1-5; SPI notes §1.2.4]

| PS1 | PS0 | BOOTN=1 | BOOTN=0 (bootloader) |
|---|---|---|---|
| 0 | 0 | I2C | I2C |
| 0 | 1 | UART-RVC | Reserved |
| 1 | 0 | UART (SHTP) | UART |
| **1** | **1** | **SPI** | SPI |

- PS0/PS1 and BOOTN are sampled at reset. For SPI, both PS pins "must be high from before reset until after the first assertion of H_INTN". "Pin 5 may be tied to VDDIO. Pin 6 must be connected to a GPIO so that the WAKE functionality can be performed." [BNO-DS §1.2.4, note 5]
- After reset, PS0/WAKE is an active-low wake input. The host drives it low, BNO asserts H_INTN (t_wk typ 150 µs), and H_INTN deasserts when CS is seen (t_csid typ 800 ns). [BNO-DS §1.2.4.3, Fig. 6-12]
- H_INTN must be serviced within about 10 ms, otherwise the BNO085 times out and retries. CEVA recommends servicing it within 1/10 of the fastest sensor period. [BNO-DS §1.2.4.1]
- NRST: driven by the host or by the board reset. t_nrst ≥ 10 ns. First H_INTN comes after t1 ≥ 90 ms plus t2 typ 4 ms. [BNO-DS §1.2.4 note 2, §6.5.3 Fig. 6-8]
- BOOTN: pull high with 10 kΩ. For DFU, connect it to a host GPIO. [BNO-DS §1.2.4 note 4]

### 1.3 Clock [BNO-DS §1.2.1, Fig. 1-7..1-10]

| Source | CLKSEL0 (pin 10) | CLKSEL1 (pin 26) | Notes |
|---|---|---|---|
| Crystal | 0 or unconnected | connected to crystal | Crystal across pins 26–27. CEVA recommends 50 ppm and "12.5pF capacitor loading". |
| External 32.768 kHz | 1 | 1 | Clock into pin 27, 50 ppm recommended |
| Internal | 1 | 0 or unconnected | Must **not** be used with UART-SHTP or UART-RVC (SPI is fine) |

- Reference schematic Fig. 1-7/1-20 shows **22 pF** to GND on each crystal pin (C4, C5). The text recommends a crystal with 12.5 pF load. These two values are not reconciled in the datasheet. Derived with the usual formula C = 2·(CL − C_stray): 12.5 pF CL with about 2–3 pF stray gives roughly 18–20 pF per cap. Check this against the crystal's datasheet.

### 1.4 External parts and decoupling [BNO-DS Fig. 1-20 SPI reference schematic]

| Item | Value in reference schematic | Source note |
|---|---|---|
| VDD (pin 3) decoupling | 0.1 µF (C1) | Fig. 1-20. No other values are stated in the text. |
| VDDIO (pin 28) decoupling | 0.1 µF (C2) | Fig. 1-20 |
| CAP (pin 9) | 0.1 µF to GND (C3) | Pin table "100nF to GND" |
| Crystal load caps | 22 pF ×2 | Fig. 1-7 / 1-20 (see 1.3) |
| BOOTN pull-up | 10 kΩ (R7) | Notes + Fig. 1-20 |
| ENV_SCL / ENV_SDA pull-ups | 2.2 kΩ ×2 (R1, R2) to 3V3 | Note 7: "should be pulled up via resistors regardless of the presence of the external sensor as the SW polls for sensors at reset" |
| Power sequencing | VDD must come up before or together with VDDIO | §6.3 |
| Unused RESV_NC (1, 7, 8, 12, 13, 21–24) | No connect | Pin table |
| General handling | "Unused inputs must always be tied to a defined logic voltage level." | §7.6 |

### 1.5 Electrical and SPI [BNO-DS §6]

| Parameter | Value |
|---|---|
| VDD (sensors) | 2.4–3.6 V (abs max −0.3…4.25 V) |
| VDDIO (µC, I/O) | 1.7–3.6 V per §6.2 (pin table says 1.65 V). Abs max 3.63 V |
| Logic pin max | VDDIO + 0.3 V |
| SPI mode | Mode 3: CPOL = 1, CPHA = 1, MSB first, 4-wire (§1.2.4.2, §6.5.2) |
| SPI max clock | **3 MHz** (t_ck min 0.33 µs), Fig. 6-6 |
| CS setup to CLK | ≥ 0.1 µs |
| I2C (host and ENV) | up to 400 kHz |
| Temp | −40…85 °C |
| MSL | JEDEC Level 1, reflow peak 260 °C (§7.5) |

### 1.6 Package and land pattern [BNO-DS §7.1 Fig. 7-1, §7.2 Fig. 7-2]

| Item | Value |
|---|---|
| Body | 5.20 × 3.80 mm, height max 1.18 mm |
| Package pads (bottom view) | 20× 0.250 × 0.475 mm on the long sides, 8× 0.375 × 0.250 mm on the short sides, 0.5 mm pitch |
| Pin layout (top view) | Pin 1 corner; 1 + 20…28 on one long edge; 2–5 on a short edge; 6–15 on the other long edge; 16–19 on the other short edge |
| Recommended land, long-side pads | 0.25 × 0.675 mm, pitch 0.5 mm. Pads run from the body outline inward (outer edge flush with the 3.8 mm outline; inner edge 1.225 mm from centre) |
| Recommended land, short-side pads | 0.25 mm wide, pitch 0.5 mm. Dimension "2.025" from centre to inner pad edge, "0.575" to the 5.2 mm outline (derived from the drawing: pads ≈ 0.575 mm long, ending at the outline) |

### 1.7 KiCad library check (tag 9.0.9)

| Item | Result | Source |
|---|---|---|
| Footprint `Package_LGA:LGA-28_5.2x3.8mm_P0.5mm` | **Exists.** 28 pads, all 0.254 × 0.675 mm. Long-side pad centres at ±1.6625 mm (pad spans 1.325–2.000 mm from centre). Short-side pad centres at ±2.3875 mm (spans 2.050–2.725). Pitch 0.5 mm, numbering matches the BNO pinout (1 top-left, CCW). | https://gitlab.com/kicad/libraries/kicad-footprints/-/blob/9.0.9/Package_LGA.pretty/LGA-28_5.2x3.8mm_P0.5mm.kicad_mod |
| Match against CEVA Fig. 7-2 | **Pitch and topology match; pad placement does not.** KiCad pads stick out about 0.1 mm past the 3.8 mm body edge on the long sides (CEVA: flush, 1.225–1.900). On the short sides KiCad pads are 0.675 mm long and stick out about 0.125 mm past the 5.2 mm edge (CEVA: about 0.575 mm, 2.025–2.600). Derived by comparing the numbers. For hand soldering, the outward extension is generally harmless. To match CEVA exactly, move or shorten the pads. | – |
| Symbol BNO085/BNO080 | **None** in `Sensor_Motion` (only BNO055 and BMF055, both of which use the LGA-28 footprint above). A custom symbol is needed. | https://gitlab.com/kicad/libraries/kicad-symbols/-/blob/9.0.9/Sensor_Motion.kicad_sym |
| LCSC / JLC part | BNO085, **C5189642**, "LGA-28(3.8x5.2)", Extended | https://jlcpcb.com/partdetail/C5189642 |

### 1.8 SHTP / SH-2 protocol facts

SHTP header (4 bytes, precedes every cargo) [SHTP §2.2.1 Fig. 2]

| Byte | Field | Notes |
|---|---|---|
| 0 | Length LSB | Bits 14:0 = total bytes **including** the 4-byte header. Bit 15 = continuation flag. 0xFFFF reserved/error. Length 0 = null header/no cargo. |
| 1 | Length MSB | |
| 2 | Channel | |
| 3 | SeqNum | Per channel and per direction, increments for each cargo |

BNO08X channels [BNO-DS §1.3 list]: 0 = SHTP command, 1 = executable (write 1 = reset, 2 = on, 3 = sleep; read 1 = reset complete), 2 = SH-2 control, 3 = input sensor reports (normal), 4 = wake input reports, 5 = gyro-integrated rotation vector.
After reset the BNO sends: an SHTP advertisement, then a reset message on ch 1, then an unsolicited initialization message on ch 2 [BNO-DS §5.2.1].

Sensor report IDs and Q-points [SH2 §6.5.10–6.5.19]

| Report | ID | Units | Q-point (data) | Extra | Input report length |
|---|---|---|---|---|---|
| Rotation Vector | 0x05 | unit quaternion (i, j, k, real) | 14 | Accuracy estimate (rad) Q12. Change-sensitivity Q13 | 14 bytes |
| Game Rotation Vector | 0x08 | unit quaternion (i, j, k, real) | 14 | Change-sensitivity Q13 | 12 bytes |
| Gravity | 0x06 | m/s² | 8 | | 10 bytes |
| Linear Acceleration | 0x04 | m/s² | 8 | | 10 bytes |
| Gyroscope Calibrated | 0x02 | rad/s | 9 | | 10 bytes |
| Magnetic Field Calibrated | 0x03 | µT | 4 | | 10 bytes |

Common input-report prefix: byte 0 = report ID, 1 = sequence number, 2 = status (bits 1:0 accuracy 0–3; bits 7:2 = upper 6 bits of delay), 3 = delay LSB (units 100 µs). Then int16 little-endian axis values [SH2 §6.5 common fields]. Batches on ch 3/4 are prefixed with a Base Timestamp Reference record (0xFB) and may contain Timestamp Rebase (0xFA) [SH2 §7.2].

Set Feature Command 0xFD (host → BNO, channel 2), 17 bytes [SH2 §6.5.4 Fig. 78]

| Byte | Field |
|---|---|
| 0 | 0xFD |
| 1 | Feature report ID (e.g. 0x05) |
| 2 | Feature flags (bit0 change-sens. relative, bit1 change-sens. enable, bit2 wake-up enable, bit3 always-on enable) |
| 3–4 | Change sensitivity (LSB first) |
| 5–8 | Report interval, **µs**, uint32 LE |
| 9–12 | Batch interval, µs, uint32 LE (0 = do not delay) |
| 13–16 | Sensor-specific configuration word |

The BNO responds with Get Feature Response 0xFC, same layout. Worked example in [BNO-DS §5.2.2 Fig. 5-1]: SHTP header `15 00 02 seq`, then `FD 01 00 00 00 60 EA 00 00 ...` (accelerometer, 60 000 µs). Header length 0x15 = 21 = 4 + 17.

Product ID Request 0xF9 (channel 2): byte 0 = 0xF9, byte 1 = reserved [SH2 §6.3.1].
Product ID Response 0xF8, 16 bytes: 0 = 0xF8, 1 = reset cause (1 POR, 2 internal, 3 WDT, 4 external, 5 other), 2 = SW major, 3 = SW minor, 4–7 = SW part number (LE), 8–11 = build number (LE), 12–13 = SW version patch, 14–15 = reserved [SH2 §6.3.2].

---

## 2. ESP32-S3-WROOM-1 / -1U [ESP-DS v1.8]

### 2.1 Dimensions [ESP-DS §10, Fig. 10-1/10-2]

| Variant | W × L × H (mm) | Notes |
|---|---|---|
| WROOM-1 (PCB antenna) | 18.0 ±0.2 × 25.5 ±0.2 × 3.1 ±0.15 | Antenna area 6 mm at top. Shield 15.8 × 17.6 |
| WROOM-1U (U.FL) | 18.0 ±0.2 × 19.2 ±0.2 × 3.2 ±0.15 | |
| Both | 40 castellated pads Ø0.55 mm, 1.27 mm pitch; pads 0.9 × 0.85 / 0.45; EPAD (pin 41) = GND, 3×3 grid | Soldering EPAD is "not a must" (thermal) [§9 notes] |

### 2.2 Module pins [ESP-DS Table 3-1]

| Pin | Name | Main functions |
|---|---|---|
| 1 | GND | |
| 2 | 3V3 | Supply |
| 3 | EN | High = on. "Do not leave the EN pin floating." |
| 4 | IO4 | RTC_GPIO4, TOUCH4, ADC1_CH3 |
| 5 | IO5 | ADC1_CH4 |
| 6 | IO6 | ADC1_CH5 |
| 7 | IO7 | ADC1_CH6 |
| 8 | IO15 | U0RTS, ADC2_CH4, XTAL_32K_P |
| 9 | IO16 | U0CTS, ADC2_CH5, XTAL_32K_N |
| 10 | IO17 | U1TXD, ADC2_CH6 |
| 11 | IO18 | U1RXD, ADC2_CH7, CLK_OUT3 |
| 12 | IO8 | ADC1_CH7, SUBSPICS1 |
| 13 | IO19 | U1RTS, ADC2_CH8, **USB_D−** |
| 14 | IO20 | U1CTS, ADC2_CH9, **USB_D+** |
| 15 | IO3 | ADC1_CH2 (**strap**, JTAG source) |
| 16 | IO46 | (**strap**) |
| 17 | IO9 | FSPIHD |
| 18 | IO10 | FSPICS0 |
| 19 | IO11 | FSPID |
| 20 | IO12 | FSPICLK |
| 21 | IO13 | FSPIQ |
| 22 | IO14 | FSPIWP |
| 23 | IO21 | |
| 24 | IO47 | SPICLK_P_DIFF (1.8 V domain on R16V modules) |
| 25 | IO48 | SPICLK_N_DIFF (1.8 V domain on R16V modules) |
| 26 | IO45 | (**strap**, VDD_SPI) |
| 27 | IO0 | (**strap**, boot) |
| 28 | IO35 | SPIIO6 – used by octal PSRAM on R8/R16V |
| 29 | IO36 | SPIIO7 – used by octal PSRAM on R8/R16V |
| 30 | IO37 | SPIDQS – used by octal PSRAM on R8/R16V |
| 31 | IO38 | |
| 32 | IO39 | MTCK |
| 33 | IO40 | MTDO |
| 34 | IO41 | MTDI |
| 35 | IO42 | MTMS |
| 36 | RXD0 | U0RXD / GPIO44 |
| 37 | TXD0 | U0TXD / GPIO43 |
| 38 | IO2 | ADC1_CH1 |
| 39 | IO1 | ADC1_CH0 |
| 40 | GND | |
| 41 | EPAD | GND |

GPIO availability:
- GPIO26–34 are not brought out to module pins (absent from Table 3-1; used internally for flash/PSRAM).
- On **N8 / N16 (no PSRAM)** and **N4R2/N8R2/N16R2 (quad PSRAM)**, all 36 listed IOs are usable.
- On **N8R8 / N16R8 / N4R8 / N16R16V (octal PSRAM)**, **IO35, IO36, IO37 are not available** (Table 3-1 note b).

### 2.3 Strapping [ESP-DS §4, Tables 4-1, 4-3, 4-4, 4-5]

| Pin | Default (internal) | Normal SPI boot | Download boot | Notes |
|---|---|---|---|---|
| GPIO0 | weak pull-up → 1 | **1** | **0** | Boot mode |
| GPIO46 | weak pull-down → 0 | any | **0** | Also ROM-message printing control |
| GPIO45 | weak pull-down → 0 | **0** (VDD_SPI = 3.3 V, default with eFuses unburnt) | 0 | 1 = 1.8 V flash regulator; keep 0 for 3.3 V flash modules |
| GPIO3 | floating, no pull | only matters if EFUSE_STRAP_JTAG_SEL = 1 | – | Default eFuse: JTAG source = USB Serial/JTAG, GPIO3 ignored |

Joint Download Boot (GPIO0 = 0, GPIO46 = 0) supports USB-Serial-JTAG, USB-OTG and UART download. Strap hold time t_H ≥ 3 ms after EN goes high. Power-up: rails stable ≥ 50 µs before EN rises; EN low ≥ 50 µs to reset (§4.5).

### 2.4 EN / decoupling (peripheral schematic) [ESP-DS §9, Fig. 9-1]

| Item | Value |
|---|---|
| 3V3 bulk | C1 = 22 µF |
| 3V3 decoupling | C3 = 0.1 µF |
| EN RC | R1/C2 shown "TBD". The text says: "usually R = 10 kΩ and C = 1 µF", adjust to power-up timing |
| EN button cap | C8 = 0.1 µF (with SW1, R7 = 0 Ω) |
| USB D−/D+ | IO19/IO20 via R6/R4 = 0 Ω; C6/C5 "TBD", marked NC |
| 32 kHz crystal (optional) | IO15/IO16, 12 pF (NC), ESR max 70 kΩ |

### 2.5 Ordering codes [ESP-DS Tables 1-1, 1-2] (same list for -1 and -1U)

| Code | Flash | PSRAM | Temp |
|---|---|---|---|
| N4 | 4 MB QSPI | – | −40…85 °C |
| N8 | 8 MB QSPI | – | −40…85 °C |
| N16 | 16 MB QSPI | – | −40…85 °C |
| H4 | 4 MB QSPI | – | −40…105 °C |
| N4R2 / N8R2 / N16R2 | 4/8/16 MB | 2 MB quad | −40…85 °C |
| N4R8 / N8R8 / N16R8 | 4/8/16 MB | 8 MB octal | −40…65 °C (85 °C with PSRAM ECC) |
| N16R16VA | 16 MB | 16 MB octal (1.8 V) | −40…65 °C |

**Recommendation (no PSRAM): ESP32-S3-WROOM-1-N8.** It has no PSRAM, so all 36 IOs including IO35–37 are free, it is rated −40…85 °C, and 8 MB flash. LCSC **C2913198** (https://www.lcsc.com/product-detail/C2913198.html). N4 or N16 also work if flash size matters. Avoid R8/R16V variants: they take IO35–37 and are rated to 65 °C only.

### 2.6 KiCad (tag 9.0.9)

| Item | Result |
|---|---|
| Symbol `RF_Module:ESP32-S3-WROOM-1` | Exists. Footprint field `RF_Module:ESP32-S3-WROOM-1`, fp filter `ESP32?S3?WROOM?1*` |
| Symbol ESP32-S3-WROOM-1U | **Does not exist** in 9.0.9 (only MINI-1U). The WROOM-1 symbol has the same pinout and the filter also matches the -1U footprint. |
| Footprint `RF_Module:ESP32-S3-WROOM-1` | Exists (62 pad entries, including EPAD sub-pads) |
| Footprint `RF_Module:ESP32-S3-WROOM-1U` | **Exists** |

Sources: https://gitlab.com/kicad/libraries/kicad-symbols/-/blob/9.0.9/RF_Module.kicad_sym , https://gitlab.com/kicad/libraries/kicad-footprints/-/tree/9.0.9/RF_Module.pretty

---

## 3. ATECC608B

### 3.1 SOIC-8 pinout [ECC-SUM Fig. 1]

| Pin | Name | Pin | Name |
|---|---|---|---|
| 1 | NC | 8 | VCC |
| 2 | NC | 7 | NC |
| 3 | NC | 6 | SCL |
| 4 | GND | 5 | SDA |

Supply 2.0–5.5 V. I/O levels 1.8–5.5 V. I2C up to 1 MHz. Sleep current typ 30 nA [ECC-SUM]. KiCad: `Security:ATECC608B-SSHDA` symbol exists, footprint `Package_SO:SOIC-8_3.9x4.9mm_P1.27mm` [KICAD-SYM Security.kicad_sym]. No TNGTLS/TFLXTLS-specific symbol exists. The pinout is the same, so the SSHDA symbol can be reused.

### 3.2 Variants

| Variant | Default I2C addr | Slot 0 | Key generated inside / exportable | Our irreversible step needed? | Sources |
|---|---|---|---|---|---|
| **ATECC608B-TNGTLS** (Trust&GO) | 7-bit **0x35** (= 8-bit 0x6A). Can be changed once via UpdateExtra | "Primary Private Key", P-256 private key, "Permanent, Ext Sign, ECDH", "Slot is secret". Public key can always be regenerated | Feature list: "One Permanent Primary P-256 … Private Key **Fixed at Manufacturing Time**". The slot is secret (not readable). Explicit confirmation that it was generated on-chip: **UNVERIFIED** for TNG slot 0 (the ATECC608B summary says internal key generation means "the private key can never be known outside of the device") | **No.** "The ATECC608B-TNGTLS configuration is fixed and cannot be modified by the customer". Pre-provisioned with a device certificate signed by Microchip. Only slots 2–4, 6 and 8 can optionally be locked by us. | [TNG] §2.1, §2.2.3, §2.2.4, Features; [ECC-SUM] §1.2 |
| **ATECC608B-TFLXTLS** (TrustFLEX) | 7-bit **0x36** (= 8-bit 0x6C). Changeable via UpdateExtra | Same as TNG: P-256 "Primary Private Key", secret, Ext Sign + ECDH | "Permanent Primary … Private Key Fixed at Manufacturing Time" | **No** for slot 0. Same locked configuration as Trust&GO. Optional per-slot locks (2–6, 8, 10–13, 15). Custom keys or certs require Microchip's provisioning flow. | [TFLX] §2.1, §2.2.4, Features; [TNG] §6.3 |
| **ATECC608B-SSHDA** (blank, SOIC) / **-MAHDA** (blank, UDFN). Also sold as TrustCUSTOM -TCSMS/-TCSMU | 8-bit **0xC0** (7-bit 0x60). This is the esp-cryptoauthlib default for TrustCustom; the full Microchip datasheet is under NDA, so not confirmed from Microchip directly | Empty or unconfigured | GenKey generates keys internally ([ECC-SUM] §1.2) | **Yes.** It ships unconfigured. You must write the config zone, then Lock config and data zones ("prevents future modifications" – cryptoauthlib `calib_lock.c`), then GenKey slot 0. esp_cryptoauth_utility does this for TrustCustom. | [ECC-SUM] Table 3-1 note 3; [ESP-CAL] Kconfig + utility README; https://github.com/MicrochipTech/cryptoauthlib/blob/main/lib/calib/calib_lock.c |

### 3.3 Orderable SOIC-8 part numbers

| Part | Description | LCSC |
|---|---|---|
| ATECC608B-TNGTLSS-G | Trust&GO, provisioned, 8-SOIC, 2K MOQ | none found (UNVERIFIED) |
| ATECC608B-TNGTLSS-C | Trust&GO, provisioned, 8-SOIC, 100-unit reel | none found |
| ATECC608B-TNGTLSS-B | Trust&GO, prototype, 8-SOIC, 10-unit bulk | none found (Digi-Key lists it) |
| ATECC608B-TFLXTLSS | TrustFLEX, provisioned, 8-SOIC, 2K MOQ | none found |
| ATECC608B-TFLXTLSS-PROTO | TrustFLEX, provisioned prototype, 8-SOIC, 10 units | none found |
| ATECC608B-SSHDA-T / -B | Blank, I2C, SOIC, reel 4000 / tube 100 | **C1518769** (-T) https://www.lcsc.com/product-detail/C1518769.html |
| ATECC608B-SSHCZ-B | Blank, single-wire (not I2C), SOIC | C1020341 (JLC) – wrong interface for this design |

Sources: TNG ordering https://onlinedocs.microchip.com/oxy/GUID-59F7F830-64CA-4EE1-A21D-C5745DEC9509-en-US-2/GUID-ADB76E99-DC24-4AF5-9900-BED214AAAF86.html ; TFLX ordering https://onlinedocs.microchip.com/oxy/GUID-8F01540E-14A9-479E-9D27-FFFB14DE474E-en-US-2/GUID-ADB76E99-DC24-4AF5-9900-BED214AAAF86.html ; blank codes [ECC-SUM] "Product Identification System".
Note: a search snippet says Microchip marks ATECC608B-TNGTLS "Not Recommended for new designs", and ATECC608C-TNGTLS/-TFLXTLS exist. The product page returned 403, so this is **UNVERIFIED**.

### 3.4 esp-cryptoauthlib [ESP-CAL]

- It supports Trust&GO, TrustFLEX and TrustCustom. Supported targets include ESP32-S3. Requires ESP-IDF ≥ v5.0.
- Device type Kconfig choice `ATECC608A_TYPE`: `CONFIG_ATECC608A_TNG` (default), `CONFIG_ATECC608A_TFLEX`, `CONFIG_ATECC608A_TCUSTOM`. The names say "608A" but the options also apply to 608B.
- `CONFIG_ATCA_I2C_ADDRESS` (8-bit form): default 0x6A for TNG, 0x6C for TFLEX, 0xC0 for TCUSTOM.
- Other Kconfig: `CONFIG_ATCA_I2C_SDA_PIN` (default 21), `CONFIG_ATCA_I2C_SCL_PIN` (default 22), `CONFIG_ATCA_I2C_BAUD_RATE` (default 100000, range 100k–1M), `CONFIG_ATCA_I2C_USE_LEGACY_DRIVER`, `CONFIG_ATCA_MBEDTLS_ECDSA` (IDF 5.x; IDF 6.x uses `CONFIG_MBEDTLS_HARDWARE_ATECC`).
- Utility: for TNG/TFLEX it only generates a manifest. For TrustCustom it configures the chip and generates the slot-0 key and device cert.

---

## 4. USB-A male plug

### 4.1 Discrete plug parts

| Part | LCSC | Type | Drawing | KiCad footprint (9.0.9) |
|---|---|---|---|---|
| CNC Tech **1001-011-01101** | **C2943127** | USB-A male, SMD tabs + 2 holes Ø1.10, 1.0 A, 30 V. Drawing title "USB A Male SMD Type, G/F". (LCSC lists the mounting as "Wire Soldering", which conflicts with the drawing.) | https://www.lcsc.com/datasheet/C2943127.pdf ; http://cnctech.us/pdfs/1001-011-01101.pdf | **Yes**: `Connector_USB:USB_A_CNCTech_1001-011-01101_Horizontal` |
| SHOU HAN **AM 180°** | **C2681564** | USB-A male, SMD, horizontal, 1.5 A, 30 V. The drawing shows a plug. The LCSC title says "CONN RCPT", but the gender field says Male. | https://www.lcsc.com/datasheet/C2681564.pdf | No (build from the drawing) |
| Molex 48037-2200 (reference only) | not found on LCSC | USB-A plug SMT R/A | https://www.molex.com/pdm_docs/sd/480372200_sd.pdf | Yes: `Connector_USB:USB_A_Molex_48037-2200_Horizontal` |

Other KiCad 9.0.9 plug footprints: `USB_A_Connfly_DS1098_Horizontal` (plug), `USB3_A_Plug_Wuerth_692112030100_Horizontal`. LCSC numbers for these were not checked.
Rejected: Ckmtw U-USBAM04P-F000 (C386738) and -F001 (C2895042) are listed or drawn as **female** despite "AM" in the name.

### 4.2 PCB edge as USB-A plug [USB20 Fig. 6-9 "USB Series A Plug Interface Drawing", Fig. 6-7]

| Item | Spec value |
|---|---|
| Contact width | 1.00 ±0.05 mm |
| Contact centres | Pins 2/3: 2.00 ±0.05 apart (±1.00 from centre line). Pins 1/4: 2.50 ±0.05 further out (±3.50 from centre). Outer span 9.70 ±0.13 (derived from Section A-A) |
| Pin order (plug face) | 1 = VBUS, 2 = D−, 3 = D+, 4 = GND (USB 2.0 Table 6-1). Pins 1 and 4 are longer (first-mate). Section A-A contact lengths 7.41 ±0.31 vs 6.41 ±0.31 from the plug face |
| Gold plate area | 4.2 mm min |
| Plug shell | 12.00 ±0.10 wide × 4.50 ±0.10 high |
| Plug insulator/contact carrier thickness | dimension "1.95 ±0.05" in Fig. 6-9. Reading it as the thickness a PCB tongue replaces is my interpretation (UNVERIFIED). Receptacle tongue 1.84 ±0.05, receptacle opening 5.12 ±0.10 high |
| Board thickness commonly used | 2.0 mm (derived from 1.95 mm). No USB-IF document defines a PCB-edge plug |
| JLCPCB 2.0 mm available? | **Yes**. Options: 0.4/0.6/0.8/1.0/1.2/1.6/2.0 mm [JLC-THK] |
| JLC gold fingers | Only with ENIG ("only when ENIG is chosen, the fingers … will be with gold"). Bevel 30° or 45° (not possible on boards < 5×5 cm; gold-finger boards/panels must be ≥ 50 mm in both dimensions). Solder mask must be fully open over the fingers [JLC-GF]. A small stick usually needs to skip bevel or be panelised (derived). |
| KiCad PCB-edge USB-A footprint | None in `Connector_PCBEdge` (9.0.9) |

---

## 5. Power, ESD, crystal, LED

### 5.1 LDO (5 V → 3.3 V)

| Part | LCSC | Pkg | I_out | Dropout | V_in | Pinout | Caps | Source |
|---|---|---|---|---|---|---|---|---|
| Diodes **AP2112K-3.3TRG1** | **C51118** (Extended) | SOT-25 (SOT-23-5) | 600 mA | 250 mV typ / 400 mV max @600 mA | 2.5–6.0 V (abs 6.5) | 1 VIN, 2 GND, 3 EN (H = on), 4 NC, 5 VOUT | C_IN = C_OUT = 1.0 µF ceramic, X5R/X7R recommended | https://www.diodes.com/assets/Datasheets/AP2112.pdf ; https://jlcpcb.com/partdetail/C51118 |
| AMS **AMS1117-3.3** | **C6186** (Basic) | SOT-223 | 1 A | 1.1 V typ / 1.3 V max @0.8 A | up to 15 V | 1 GND/ADJ, 2 VOUT (tab), 3 VIN | "22µF solid tantalum on the output will ensure stability for all operating conditions". Input cap value not specified (10 µF shown on ADJ in the adjustable app) | http://www.advanced-monolithic.com/pdf/ds1117.pdf ; https://jlcpcb.com/partdetail/C6186 |

Derived: with USB VBUS at 4.75 V min, AMS1117 headroom is 4.75 − 3.3 = 1.45 V. That is above its 1.3 V max dropout, but the margin is small. The AP2112K has more margin.

### 5.2 USB ESD

| Part | LCSC | Pinout (SOT23-6L, top) | Source |
|---|---|---|---|
| ST **USBLC6-2SC6** | **C7519** (Extended) | 1 I/O1, 2 GND, 3 I/O2, 4 I/O2, 5 VBUS, 6 I/O1 (pins 1/6 and 3/4 are pass-through pairs) | ST DS Doc ID 11265 (via https://www.lcsc.com/datasheet/C7519.pdf); https://jlcpcb.com/partdetail/C7519 . KiCad symbol `Power_Protection:USBLC6-2SC6` exists |

5.25 V stand-off, 3.5 pF line capacitance, IEC 61000-4-2 [JLC page].

### 5.3 32.768 kHz crystal for BNO085

| Part | LCSC | Pkg | CL | Tol | ESR | KiCad |
|---|---|---|---|---|---|---|
| Seiko Epson **Q13FC13500004** (FC-135, 32.768 kHz) | **C32346** (Basic) | SMD3215-2P (3.2 × 1.5 mm) | 12.5 pF | ±20 ppm | 70 kΩ | `Crystal:Crystal_SMD_3215-2Pin_3.2x1.5mm` exists |

Source: https://jlcpcb.com/partdetail/C32346. It matches the CEVA recommendation of 12.5 pF and ≤ 50 ppm. For the load caps, see 1.3: the reference schematic shows 22 pF, and the formula gives about 18–20 pF (derived).

### 5.4 LED + resistor (0603)

| Part | LCSC | Data | Source |
|---|---|---|---|
| Hubei KENTO **KT-0603R** red LED 0603 | **C2286** | Vf 1.8–2.4 V @20 mA | https://jlcpcb.com/partdetail/C2286 |
| UNI-ROYAL **0603WAF1001T5E** 1 kΩ 1 % 0603 | **C21190** | 100 mW | https://jlcpcb.com/partdetail/C21190 |

Derived: (3.3 − about 2.0 V) / 1 kΩ ≈ 1.3 mA.

---

## 6. JLCPCB capabilities [JLC-CAP, JLC-THK]

| Item | 1–2 layer | 4+ layer (multilayer) |
|---|---|---|
| Min trace/space, 1 oz | 0.10 / 0.10 mm (4/4 mil) | 0.09 / 0.09 mm (3.5/3.5 mil) |
| Min trace/space, 2 oz | 0.16 / 0.16 mm | 0.15 / 0.15 mm |
| Min via drill | 0.15 mm (0.1 mm only for boards ≤ 1 mm with ENIG/OSP) | 0.15 mm |
| Min via diameter | 0.25 mm (via pad 0.1 mm, preferably 0.15 mm, larger than the hole) | same |
| Annular ring (1 oz) | recommended 0.25 mm, abs min 0.18 mm | recommended 0.20 mm, abs min 0.15 mm |
| PTH | general annular ring ≥ 0.20 mm. Recommended PTH ≥ 0.5 mm. NPTH pad ≥ 0.45 mm | same |
| Min SMD pad | 0.25 × 0.25 mm | same |
| Thickness options | 0.4 (ENIG only, not 1-layer), 0.6 (no leaded HASL on 2-layer), 0.8, 1.0, 1.2, 1.6, 2.0 mm | same, but 0.6 mm not offered for 4-layer |
| Castellated holes | Ø ≥ 0.5 mm, ≥ 1 mm from the edge, board ≥ 10×10 mm and ≥ 0.6 mm thick | |

BNO085 land check (derived): 0.25 mm pads at 0.5 mm pitch leave a 0.25 mm gap, which is above 0.10 mm. Pads ≥ 0.25 × 0.25 mm meet the SMD-pad minimum.

### 6.1 Files and KiCad 9 plot settings [JLC-KICAD]

- Run DRC first (0 errors).
- **Gerber layers**: F.Cu, B.Cu (+ In1.Cu, In2.Cu for 4-layer), F.Mask, B.Mask, F.Silkscreen, B.Silkscreen, Edge.Cuts (one closed contour). F.Paste and B.Paste only for a stencil or SMT order.
- General: check zone fills before plotting ✔; drill marks: None; scale 1:1; plot mode Filled.
- Gerber options: **Use Protel filename extensions ✔**, **Use extended X2 format ✔**, **Include netlist attributes ✔**, coordinate format 4.6 mm.
- **Drill (Excellon)**: "Use alternate drill mode for oval holes" ✔, origin Absolute, units **Millimeters**, zeros **Decimal format**, **PTH and NPTH in single file: unticked** (gives -PTH.drl and -NPTH.drl), same folder as the Gerbers.
- Zip all Gerbers plus both .drl files into **one** .zip/.rar with English filenames. Check it in JLC's Gerber viewer. A stencil can be ordered with the paste layers included.
