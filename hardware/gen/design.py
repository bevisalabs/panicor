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


# ESP32-H2-MINI-1 (datasheet v1.6, Table 3). Pin map = firmware/main/board.h.
ESP_PINS = {
    "1": GND, "2": GND, "3": V3, "4": None,              # 4: NC
    "5": None, "6": None,                                # IO2 (MTMS), IO3 (MTDO)
    "7": None, "8": "EN",                                # 7: NC
    "9": "BNO_MISO", "10": "LED",                        # IO0 (FSPIQ), IO1
    "11": GND,
    # IO13 drives, IO14 reads the tamper mesh line (gen_pcb.py add_mesh): both ends of one
    # meander on In2.Cu, interleaved with a GND line (XTAL_32K pins, no crystal fitted)
    "12": "MESH", "13": "MESH",
    "14": GND, "15": None,                               # 15: VBAT, internally on 3V3 (default)
    "16": "BNO_SCK", "17": None,                         # IO12; 17: NC
    "18": "BNO_CS", "19": "BNO_MOSI",                    # IO4, IO5 (FSPID); order matches the BNO085 pads
    "20": "BNO_INT", "21": "SW_IN",                      # IO10; IO11 switch loop (C34, J2 via R12)
    "22": "IO8_STRAP", "23": "BOOT",                     # IO8 (strap, pulled up), IO9 (strap): test pad
    "24": None,                                          # IO22 (not on every H2 board: unused)
    "25": None,                                          # IO25 (strap, JTAG source; unused while JTAG_SEL_ENABLE = 0)
    "26": "USB_DN", "27": "USB_DP",                      # IO26 USB_D-, IO27 USB_D+
    "28": None, "29": None,                              # NC
    # IO23 (UART0 RX, console input unused) is WAKE: the pin next to BNO pad 6. IO24 TXD0.
    "30": "BNO_WAKE", "31": None,
    "32": None, "33": None, "34": None, "35": None,      # NC
    **{str(n): GND for n in range(36, 54)},              # 36-48 GND, 49 EPAD, 50-53 corner GND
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
    # ESP32-H2 EN RC: 10 kOhm / 1 uF (MINI-1 datasheet, peripheral schematic notes)
    R("R1", "10k", V3, "EN", "C25744", "10 kOhm 1% 0402"),
    C("C5", "1u", "EN", GND, "C52923?", "1 uF 10 V X5R 0402"),
    # Reset supervisor on EN (2026-11-30, hardware-tests.md "Test machine" rows 15-18): a host
    # reboot dips VBUS for milliseconds; C5 keeps EN high, the chip makes a power-on reset at
    # low voltage and samples the boot straps as "USB download", which the eFuse disables: the
    # ROM restarts in a loop until the next real power-up (a deaf dongle). An external IO9
    # pull-up did not help (row 18). The supervisor pulls EN low below 2.93 V and releases it
    # ~240 ms after 3V3 is back, so the straps are always sampled with a stable supply.
    # Open-drain: R1/C5 stay as they are. Pinout SOT-23: 1 GND, 2 /RESET, 3 VCC (verify).
    part("U5", "APX803S-29", "Supervisor", "SOT-23", {"1": GND, "2": "EN", "3": V3},
         "C143998?", "Diodes APX803S-29SA-7 (2.93 V, open-drain, 240 ms)"),
    part("U1", "ESP32-H2-MINI-1-H4S", "ESP32H2", "ESP32-H2-MINI-1", ESP_PINS,
         "", "Espressif ESP32-H2-MINI-1-H4S (4 MB flash, ESP32-H2FH4S)"),
    # IO8 strap: floating by default; pulled up so ROM download (IO9 low) and ROM messages
    # are defined (MINI-1 datasheet section 4).
    R("R11", "10k", "IO8_STRAP", V3, "C25744", "10 kOhm 1% 0402"),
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
    # pin 2 (GND); IO11 pulled up inside the chip, high = a switch open or the wire cut. R12
    # limits the current into the pin from the external wire (ESD, miswiring).
    part("J2", "switch loop", "Conn_2", "JST_SH_SM02B-SRSS-TB_1x02-1MP_P1.00mm_Horizontal",
         {"1": "SWITCH", "2": GND}, "C160402?", "JST SM02B-SRSS-TB (SH, 1.0 mm, 2 pins)"),
    R("R12", "1k", "SWITCH", "SW_IN", "C11702?", "1 kOhm 1% 0402"),
    # Test pads (not in the BOM): IO9 to force ROM download, 3V3 and GND for measurements.
    # Not brought out: EN, UART0 console, TAMPER (unused), BNO085 BOOTN (only pulled up).
    *[part(ref, name, "TestPoint", "TestPoint_Pad_1.0x1.0mm", {"1": net}, bom=False)
      for ref, name, net in [("TP1", "IO9", "BOOT"), ("TP2", "GND", GND), ("TP3", "3V3", V3)]],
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
