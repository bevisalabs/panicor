"""panicor board: parts and connectivity. Single source of truth for the schematic
(gen_sch.py), the board (gen_pcb.py) and the BOM.

Pin assignments must match firmware/main/board.h. Sources for every value are in
hardware/research.md (section numbers in comments).
"""

# Net names
GND, V3, VBUS = "GND", "+3V3", "VBUS"

# Unverified LCSC numbers are marked with "?" and must be checked before ordering
# (BOM.md lists the electrical spec, which is what matters).


def part(ref, value, symbol, footprint, pins, lcsc="", mpn="", bom=True, board=True, note=""):
    return dict(ref=ref, value=value, symbol=symbol, footprint=footprint, pins=pins, lcsc=lcsc, mpn=mpn,
                bom=bom, board=board, note=note)


def R(ref, value, a, b, lcsc, mpn):
    return part(ref, value, "R", "R_0402_1005Metric", {"1": a, "2": b}, lcsc, mpn)


def C(ref, value, a, b, lcsc, mpn, fp="C_0402_1005Metric"):
    return part(ref, value, "C", fp, {"1": a, "2": b}, lcsc, mpn)


# ESP32-C5-MINI-1-N4 (ESP32-C5-MINI-1 & MINI-1U datasheet v1.4, Table 3-1; research.md 0).
# Pin map = firmware/main/board.h. Module on top, rotated 90 degrees: pins 16-30 (USB, SPI)
# face the plug, pins 1-15 the +y edge, pins 31-45 the -y edge, pins 46-60 (GND) and the PCB antenna the tip.
# Kept free: strapping pins IO2 (MTMS), IO3 (MTDI), IO7 (JTAG source), IO25, IO26, IO27
# (boot mode / ROM messages; IO27 pulled up inside); IO0/IO1 (XTAL_32K, for a crystal on the
# battery variant); IO11 (UART0 TX, console output).
ESP_PINS = {
    "1": GND, "2": GND, "3": V3,
    "4": "BOOT",                                         # IO28: boot strap (pull-up inside), test pad TP1
    "5": None,                                           # NC
    "6": None, "7": None,                                # IO2 (MTMS), IO3 (MTDI): strapping
    # IO4 drives, IO5 reads the tamper mesh line (gen_pcb.py add_mesh): both ends of one
    # meander on In2.Cu. LP GPIOs, so the battery variant can check it from the LP core.
    "8": "MESH", "9": "MESH",
    "10": "SW_IN",                                       # IO6 (LP GPIO): switch loop (C34, J2 via R12)
    **{str(n): None for n in range(11, 16)},             # NC
    "16": None, "17": None,                              # IO0, IO1 (XTAL_32K_P/N): free
    "18": None,                                          # NC
    "19": None,                                          # IO7: JTAG source strap (no pull), left open
    # IO8..IO10 face BNO pads 20, 19, 18 (MISO, SCK, CS) in the same order; MOSI (pad 17) goes
    # to IO15 on the other side of the USB pins.
    "20": "BNO_MISO", "21": "BNO_SCK", "22": "BNO_CS",   # IO8, IO9, IO10
    "23": "USB_DN", "24": "USB_DP",                      # IO13 USB_D-, IO14 USB_D+
    "25": None,                                          # NC
    "26": "BNO_MOSI",                                    # IO15 (GPIO15 on the N4: no PSRAM)
    **{str(n): None for n in range(27, 31)},             # NC
    "31": "LED", "32": "BNO_INT",                        # IO23, IO24
    "33": None, "34": None, "35": None,                  # IO25, IO26, IO27: strapping
    "36": None, "37": None, "38": None,                  # NC
    "39": None,                                          # TX0 (IO11): console output, not brought out
    # RX0 (IO12) is WAKE: UART0 RX is not used as console input (as on the C5 devkit).
    "40": "BNO_WAKE",
    "41": None, "42": GND, "43": GND, "44": None,        # 41, 44: NC
    "45": "EN",
    "46": GND, "47": GND, "48": GND,
    "49": None,                                          # NC (ANT2 on the MINI-1U); radio unused
    **{str(n): GND for n in range(50, 66)},              # 50-60 GND, 61 EPAD, 62-65 corner GND
}

# NRST (pin 11) is on the ESP32's EN net (reset RC R1/C5): no separate line that switches the
# sensor off; pulling it low resets the ESP32 as well (PLAN.md C12).
BNO_PINS = {  # research.md 1.1 / 1.4
    "1": None, "2": GND, "3": V3, "4": "BNO_BOOTN", "5": V3, "6": "BNO_WAKE",
    "7": None, "8": None, "9": "BNO_CAP", "10": GND, "11": "EN", "12": None, "13": None,
    "14": "BNO_INT", "15": "BNO_ENV_SCL", "16": "BNO_ENV_SDA", "17": "BNO_MOSI", "18": "BNO_CS",
    "19": "BNO_SCK", "20": "BNO_MISO", "21": None, "22": None, "23": None, "24": None,
    "25": GND, "26": "BNO_XO", "27": "BNO_XI", "28": V3,
}

PARTS = [
    # USB-A plug (research.md 4.1); shield tied to GND (bus-powered stick).
    part("J1", "USB-A plug", "USB_A", "USB_A_CNCTech_1001-011-01101_Horizontal",
         {"1": VBUS, "2": "USB_DN", "3": "USB_DP", "4": GND, "SH": GND},
         "C2943127", "CNC Tech 1001-011-01101"),
    # ESD (research.md 5.2): I/O1 = pins 1/6, I/O2 = pins 3/4 (pass-through pairs)
    part("U2", "USBLC6-2SC6", "USBLC6", "SOT-23-6",
         {"1": "USB_DN", "2": GND, "3": "USB_DP", "4": "USB_DP", "5": VBUS, "6": "USB_DN"},
         "C7519", "STMicroelectronics USBLC6-2SC6"),
    # LDO (research.md 5.1)
    part("U3", "AP2112K-3.3", "AP2112K", "SOT-23-5",
         {"1": VBUS, "2": GND, "3": VBUS, "4": None, "5": V3},
         "C51118", "Diodes AP2112K-3.3TRG1"),
    C("C1", "1u", VBUS, GND, "C52923?", "1 uF 10 V X5R 0402"),
    C("C2", "1u", V3, GND, "C52923?", "1 uF 10 V X5R 0402"),
    C("C3", "22u", V3, GND, "C45783?", "22 uF 6.3 V X5R 0805", fp="C_0805_2012Metric"),
    C("C4", "100n", V3, GND, "C1525", "100 nF 16 V X7R 0402"),
    # ESP32-C5 EN RC: 10 kOhm / 1 uF (MINI-1 datasheet, peripheral schematic notes)
    R("R1", "10k", V3, "EN", "C25744", "10 kOhm 1% 0402"),
    C("C5", "1u", "EN", GND, "C52923?", "1 uF 10 V X5R 0402"),
    part("U1", "ESP32-C5-MINI-1-N4", "ESP32C5", "ESP32-C5-MINI-1", ESP_PINS,
         "", "Espressif ESP32-C5-MINI-1-N4 (ESP32-C5HF4, 4 MB flash in package, chip v1.2+)"),
    # BNO085 in SPI mode (research.md 1.2-1.4)
    part("U4", "BNO085", "BNO085", "LGA-28_5.2x3.8mm_P0.5mm", BNO_PINS, "C5189642", "CEVA BNO085"),
    C("C6", "100n", V3, GND, "C1525", "100 nF 16 V X7R 0402"),    # VDD
    C("C7", "100n", V3, GND, "C1525", "100 nF 16 V X7R 0402"),    # VDDIO
    C("C8", "100n", "BNO_CAP", GND, "C1525", "100 nF 16 V X7R 0402"),
    part("Y1", "32.768k", "Crystal", "Crystal_SMD_3215-2Pin_3.2x1.5mm", {"1": "BNO_XI", "2": "BNO_XO"},
         "C32346", "Epson FC-135 32.768 kHz 12.5 pF 20 ppm (Q13FC13500004)"),
    C("C9", "18p", "BNO_XI", GND, "C1549?", "18 pF 50 V C0G 0402"),
    C("C10", "18p", "BNO_XO", GND, "C1549?", "18 pF 50 V C0G 0402"),
    R("R2", "10k", "BNO_BOOTN", V3, "C25744", "10 kOhm 1% 0402"),
    R("R3", "2.2k", "BNO_ENV_SCL", V3, "C25879?", "2.2 kOhm 1% 0402"),
    R("R4", "2.2k", "BNO_ENV_SDA", V3, "C25879?", "2.2 kOhm 1% 0402"),
    # PS0/WAKE high before the ESP drives it (SPI strap at power-up), CS idle high, NRST idle high
    R("R8", "10k", "BNO_WAKE", V3, "C25744", "10 kOhm 1% 0402"),
    R("R9", "10k", "BNO_CS", V3, "C25744", "10 kOhm 1% 0402"),
    # Status LED (research.md 5.4): K = pad 1
    part("D1", "red", "LED", "LED_0603_1608Metric", {"1": GND, "2": "LED_A"}, "C2286", "KENTO KT-0603R"),
    R("R7", "1k", "LED", "LED_A", "C11702?", "1 kOhm 1% 0402"),
    # Switch loop (PLAN.md C34 #5): normally-closed switches in series between J2 pin 1 and
    # pin 2 (GND); IO6 pulled up inside the chip, high = a switch open or the wire cut. R12
    # limits the current into the pin from the external wire (ESD, miswiring).
    part("J2", "switch loop", "Conn_2", "JST_SH_SM02B-SRSS-TB_1x02-1MP_P1.00mm_Horizontal",
         {"1": "SWITCH", "2": GND}, "C160402?", "JST SM02B-SRSS-TB (SH, 1.0 mm, 2 pins)"),
    R("R12", "1k", "SWITCH", "SW_IN", "C11702?", "1 kOhm 1% 0402"),
    # Test pads (not in the BOM): IO28 to force ROM download (low at reset = joint download
    # mode 0: USB-Serial-JTAG), 3V3 and GND for measurements.
    # Not brought out: EN, UART0 console, BNO085 BOOTN (only pulled up).
    *[part(ref, name, "TestPoint", "TestPoint_Pad_1.0x1.0mm", {"1": net}, bom=False)
      for ref, name, net in [("TP1", "IO28", "BOOT"), ("TP2", "GND", GND), ("TP3", "3V3", V3)]],
    # ERC drivers for nets fed from the connector (schematic only)
    part("#FLG01", "PWR_FLAG", "PWR_FLAG", "", {"1": VBUS}, bom=False, board=False),
    part("#FLG02", "PWR_FLAG", "PWR_FLAG", "", {"1": GND}, bom=False, board=False),
]


def nets():
    """Sorted list of all net names."""
    return sorted({n for p in PARTS for n in p["pins"].values() if n})


def check():
    refs = [p["ref"] for p in PARTS]
    assert len(refs) == len(set(refs)), "duplicate reference"
    counts = {}
    for p in PARTS:
        for n in p["pins"].values():
            if n:
                counts[n] = counts.get(n, 0) + 1
    single = [n for n, c in counts.items() if c < 2]
    assert not single, f"nets with a single connection: {single}"


check()
