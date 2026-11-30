#!/usr/bin/env python3
"""Generate hardware/lib/panicor.kicad_sym and hardware/panicor.kicad_sch from design.py.

Every connected pin gets a net label at its end, every unused pin a no-connect flag, so the
netlist is exactly design.PARTS. Run: python3 hardware/gen/gen_sch.py
"""
import math
import os
import uuid

import design

HW = os.path.normpath(os.path.join(os.path.dirname(__file__), ".."))
NS = uuid.UUID("6f1b8f0e-2c55-4d0e-9a51-7a1c0c8f3a10")
G = 2.54  # pin pitch
PIN_LEN = 2.54


def uid(*key):
    return str(uuid.uuid5(NS, "/".join(key)))


def q(s):
    return '"' + str(s).replace("\\", "\\\\").replace('"', '\\"') + '"'


FONT = "(effects (font (size 1.27 1.27)))"
FONT_HIDE = "(effects (font (size 1.27 1.27)) (hide yes))"

# ---------------------------------------------------------------- symbols


def box(left, right, width, top=(), bottom=()):
    """Pins: (number, name, type) or None for a gap. Returns (pins, rect) in lib units."""
    rows = max(len(left), len(right))
    h = (rows + 1) * G
    pins = []
    y0 = (rows - 1) * G / 2
    for side, lst in (("L", left), ("R", right)):
        for i, p in enumerate(lst):
            if p is None:
                continue
            y = y0 - i * G
            if side == "L":
                pins.append((p, -width / 2 - PIN_LEN, y, 0))
            else:
                pins.append((p, width / 2 + PIN_LEN, y, 180))
    x0 = -(len(top) - 1) * G / 2
    for i, p in enumerate(top):
        pins.append((p, x0 + i * G, h / 2 + PIN_LEN, 270))
    x0 = -(len(bottom) - 1) * G / 2
    for i, p in enumerate(bottom):
        pins.append((p, x0 + i * G, -h / 2 - PIN_LEN, 90))
    return pins, (-width / 2, h / 2, width / 2, -h / 2)


def two_pin(names=("~", "~")):
    pins = [(("1", names[0], "passive"), 0, 3.81, 270), (("2", names[1], "passive"), 0, -3.81, 90)]
    return pins, (-1.016, 2.54, 1.016, -2.54)


P, PI, PO, BI, IN, OUT, NC, OC = "passive", "power_in", "power_out", "bidirectional", "input", "output", "no_connect", "open_collector"

SYMBOLS = {}


def sym(name, ref, pins_rect, desc, graphics=None, show_pin_numbers=True, show_pin_names=True):
    pins, rect = pins_rect
    SYMBOLS[name] = dict(ref=ref, pins=pins, rect=rect, desc=desc, graphics=graphics,
                         show_numbers=show_pin_numbers, show_names=show_pin_names)


sym("R", "R", two_pin(), "Resistor", show_pin_numbers=False, show_pin_names=False)
sym("C", "C", two_pin(), "Capacitor", show_pin_numbers=False, show_pin_names=False,
    graphics=["(polyline (pts (xy -1.524 0.508) (xy 1.524 0.508)) (stroke (width 0.3) (type default)) (fill (type none)))",
              "(polyline (pts (xy -1.524 -0.508) (xy 1.524 -0.508)) (stroke (width 0.3) (type default)) (fill (type none)))",
              "(polyline (pts (xy 0 2.54) (xy 0 0.508)) (stroke (width 0) (type default)) (fill (type none)))",
              "(polyline (pts (xy 0 -2.54) (xy 0 -0.508)) (stroke (width 0) (type default)) (fill (type none)))"])
sym("LED", "D", ([(("1", "K", P), 0, -3.81, 90), (("2", "A", P), 0, 3.81, 270)], (-1.016, 2.54, 1.016, -2.54)),
    "LED (pin 1 cathode, bottom)", show_pin_names=False,
    graphics=["(polyline (pts (xy -1.27 -0.762) (xy 1.27 -0.762)) (stroke (width 0.254) (type default)) (fill (type none)))",
              "(polyline (pts (xy -1.27 0.762) (xy 1.27 0.762) (xy 0 -0.762) (xy -1.27 0.762)) (stroke (width 0.254) (type default)) (fill (type none)))",
              "(polyline (pts (xy 0 2.54) (xy 0 0.762)) (stroke (width 0) (type default)) (fill (type none)))",
              "(polyline (pts (xy 0 -2.54) (xy 0 -0.762)) (stroke (width 0) (type default)) (fill (type none)))"])
sym("Crystal", "Y", two_pin(), "Crystal", show_pin_names=False)
sym("TestPoint", "TP", ([(("1", "1", P), 0, -2.54, 90)], (-1.27, 1.27, 1.27, 0)), "Test pad",
    show_pin_numbers=False, show_pin_names=False)
sym("PWR_FLAG", "#FLG", ([(("1", "pwr", PO), 0, -2.54, 90)], (-1.27, 1.27, 1.27, 0)), "ERC power flag",
    show_pin_numbers=False, show_pin_names=False)
sym("USB_A", "J", box([("1", "VBUS", P), ("2", "D-", P), ("3", "D+", P), ("4", "GND", P), ("SH", "Shield", P)], [], 10.16),
    "USB 2.0 type A plug")
sym("Supervisor", "U", box([("3", "VCC", PI)], [("2", "~{RESET}", OC), ("1", "GND", PI)], 7.62), "Voltage supervisor, open-drain reset")
sym("Conn_2", "J", box([("1", "SW", P), ("2", "GND", P)], [], 7.62), "2-pin connector")
sym("USBLC6", "U", box([("1", "I/O1", P), ("3", "I/O2", P), ("5", "VBUS", P)],
                       [("6", "I/O1", P), ("4", "I/O2", P), ("2", "GND", P)], 10.16),
    "USBLC6-2SC6 USB ESD protection")
sym("AP2112K", "U", box([("1", "VIN", PI), ("3", "EN", IN), None], [("5", "VOUT", PO), ("4", "NC", NC), ("2", "GND", PI)], 10.16),
    "AP2112K-3.3 600 mA LDO")
sym("BNO085", "U", box(
    [("3", "VDD", PI), ("28", "VDDIO", PI), ("9", "CAP", P), ("2", "GND", PI), ("25", "GND", PI), None,
     ("10", "CLKSEL0", IN), ("27", "XIN32", IN), ("26", "XOUT32/CLKSEL1", BI), None, ("5", "PS1", IN), ("4", "BOOTN", IN)],
    [("18", "H_CSN", IN), ("19", "H_SCL/SCK", BI), ("17", "SA0/H_MOSI", IN), ("20", "H_SDA/H_MISO", BI),
     ("14", "H_INTN", OUT), ("11", "NRST", IN), ("6", "PS0/WAKE", IN), None, ("15", "ENV_SCL", BI), ("16", "ENV_SDA", BI)],
    35.56,
    bottom=[(n, "RESV", NC) for n in ("1", "7", "8", "12", "13", "21", "22", "23", "24")]),
    "CEVA BNO085 9-axis IMU with sensor fusion, LGA-28")
ESP_NAMES = {"1": "GND", "2": "GND", "3": "3V3", "4": "NC", "5": "IO2/MTMS", "6": "IO3/MTDO", "7": "NC", "8": "EN",
             "9": "IO0/FSPIQ", "10": "IO1/FSPICS0", "11": "GND", "12": "IO13/XTAL_32K_P", "13": "IO14/XTAL_32K_N",
             "14": "GND", "15": "VBAT", "16": "IO12", "17": "NC", "18": "IO4/FSPICLK", "19": "IO5/FSPID",
             "20": "IO10", "21": "IO11", "22": "IO8", "23": "IO9", "24": "IO22", "25": "IO25", "26": "IO26/USB_D-",
             "27": "IO27/USB_D+", "28": "NC", "29": "NC", "30": "RXD0/IO23", "31": "TXD0/IO24", "32": "NC", "33": "NC",
             "34": "NC", "35": "NC", **{str(n): "GND" for n in range(36, 49)}, "49": "EPAD/GND",
             **{str(n): "GND" for n in range(50, 54)}}
ESP_GND = ["1", "2", "11", "14"] + [str(n) for n in range(36, 54)]
ESP_NC = ["4", "7", "17", "28", "29", "32", "33", "34", "35"]
_esp_left = ["3", "15", "8", None, "23", "22", "25", None, "26", "27", None, "30", "31", None, "5", "6"]
_esp_right = ["18", "19", "9", "10", "20", "21", "16", "24", None, "12", "13"]


def _esp_pin(n):
    if n is None:
        return None
    t = PI if n in ESP_GND or n == "3" else (IN if n == "8" else (PI if n == "15" else BI))
    if n in ESP_NC:
        t = NC
    return (n, ESP_NAMES[n], t)


sym("ESP32H2", "U", box([_esp_pin(n) for n in _esp_left], [_esp_pin(n) for n in _esp_right], 58.42,
                        bottom=[_esp_pin(n) for n in ESP_GND], top=[_esp_pin(n) for n in ESP_NC]),
    "ESP32-H2-MINI-1-H4S module (ESP32-H2FH4S, 4 MB flash in package)")


def fmt(v):
    v = round(v, 4)
    return ("%.4f" % v).rstrip("0").rstrip(".") if v != int(v) else str(int(v))


def lib_symbol(name, prefix):
    s = SYMBOLS[name]
    full = f"{prefix}{name}"
    x1, y1, x2, y2 = s["rect"]
    out = [f"(symbol {q(full)}"]
    if not s["show_numbers"]:
        out.append("(pin_numbers (hide yes))")
    out.append("(pin_names (offset 0.762)" + ("" if s["show_names"] else " (hide yes)") + ")")
    out.append("(exclude_from_sim no) (in_bom yes) (on_board yes)")
    out.append(f'(property "Reference" {q(s["ref"])} (at {fmt(x2 + 1.27)} {fmt(y1)} 0) (effects (font (size 1.27 1.27)) (justify left)))')
    out.append(f'(property "Value" {q(name)} (at {fmt(x2 + 1.27)} {fmt(y1 - 2.54)} 0) (effects (font (size 1.27 1.27)) (justify left)))')
    out.append(f'(property "Footprint" "" (at 0 0 0) {FONT_HIDE})')
    out.append(f'(property "Datasheet" "" (at 0 0 0) {FONT_HIDE})')
    out.append(f'(property "Description" {q(s["desc"])} (at 0 0 0) {FONT_HIDE})')
    body = s["graphics"] or [f"(rectangle (start {fmt(x1)} {fmt(y1)}) (end {fmt(x2)} {fmt(y2)}) (stroke (width 0.254) (type default)) (fill (type background)))"]
    out.append(f'(symbol {q(name + "_0_1")} ' + " ".join(body) + ")")
    pins = []
    for (num, pname, ptype), x, y, ang in s["pins"]:
        hide = " (hide yes)" if ptype == NC and name in ("BNO085", "ESP32H2") else ""
        length = PIN_LEN if name not in ("R", "C", "LED", "Crystal", "TestPoint", "PWR_FLAG") else 1.27
        pins.append(f"(pin {ptype} line (at {fmt(x)} {fmt(y)} {ang}) (length {fmt(length)}){hide} "
                    f"(name {q(pname)} {FONT}) (number {q(num)} {FONT}))")
    out.append(f'(symbol {q(name + "_1_1")} ' + " ".join(pins) + ")")
    out.append("(embedded_fonts no))")
    return " ".join(out)


def write_symbol_library():
    body = "\n".join(lib_symbol(n, "") for n in SYMBOLS)
    path = os.path.join(HW, "lib", "panicor.kicad_sym")
    with open(path, "w") as f:
        f.write(f'(kicad_symbol_lib (version 20241209) (generator "panicor-gen") (generator_version "9.0")\n{body}\n)\n')


# ---------------------------------------------------------------- placement (schematic, mm)

PLACE = {
    "J1": (45.72, 66.04, 0), "#FLG01": (25.4, 45.72, 0), "#FLG02": (25.4, 101.6, 0),
    "U2": (99.06, 66.04, 0), "U3": (99.06, 111.76, 0),
    "C1": (78.74, 139.7, 0), "C2": (91.44, 139.7, 0), "C3": (104.14, 139.7, 0), "C4": (116.84, 139.7, 0),
    "R1": (78.74, 172.72, 0), "C5": (91.44, 172.72, 0), "U5": (116.84, 172.72, 0),
    "U1": (198.12, 116.84, 0),
    "U4": (330.2, 88.9, 0),
    "C6": (284.48, 152.4, 0), "C7": (297.18, 152.4, 0), "C8": (309.88, 152.4, 0),
    "Y1": (330.2, 152.4, 90), "C9": (322.58, 172.72, 0), "C10": (337.82, 172.72, 0),
    "R2": (360.68, 152.4, 0), "R3": (373.38, 152.4, 0), "R4": (386.08, 152.4, 0),
    "R8": (360.68, 177.8, 0), "R9": (373.38, 177.8, 0), "R10": (386.08, 177.8, 0),
    "R11": (243.84, 177.8, 0), "R12": (256.54, 177.8, 0), "J2": (276.86, 177.8, 0),
    "R7": (99.06, 215.9, 0), "D1": (99.06, 236.22, 0),
    "TP1": (45.72, 210.82, 0), "TP2": (58.42, 210.82, 0), "TP3": (45.72, 233.68, 0), "TP4": (58.42, 233.68, 0),
    "TP5": (71.12, 233.68, 0), "TP6": (45.72, 256.54, 0), "TP7": (58.42, 256.54, 0), "TP8": (71.12, 256.54, 0),
}


def pin_world(x, y, ang, sx, sy, rot):
    r = math.radians(rot)
    xr = x * math.cos(r) - y * math.sin(r)
    yr = x * math.sin(r) + y * math.cos(r)
    return sx + xr, sy - yr, (ang + rot) % 360


def label(net, x, y, outward):
    """Global label, so net names are exactly the design.py names (no sheet prefix)."""
    just = "left" if outward in (0, 90) else "right"
    return (f"(global_label {q(net)} (shape passive) (at {fmt(x)} {fmt(y)} {outward}) (fields_autoplaced yes) "
            f"(effects (font (size 1.27 1.27)) (justify {just})) (uuid {q(uid('label', net, fmt(x), fmt(y)))}) "
            f'(property "Intersheetrefs" "${{INTERSHEET_REFS}}" (at {fmt(x)} {fmt(y)} 0) {FONT_HIDE}))')


def placed_symbol(p, root):
    sx, sy, rot = PLACE[p["ref"]]
    s = SYMBOLS[p["symbol"]]
    x1, y1, x2, y2 = s["rect"]
    u = uid("sym", p["ref"])
    fp = f"panicor:{p['footprint']}" if p["footprint"] else ""
    if p["symbol"] in ("R", "C", "LED", "Crystal", "TestPoint", "PWR_FLAG"):
        ref_xy = (sx + x2 + 2.54, sy - y1) if rot == 0 else (sx + 3.81, sy - 3.81)
        val_xy = (ref_xy[0], ref_xy[1] + 2.54)
    else:  # boxes: above the body, clear of the pin labels
        top = sy - y1 - 1.27 - (PIN_LEN if any(a == 270 for *_, a in s["pins"]) else 0)
        ref_xy = (sx + x1, top - 2.54)
        val_xy = (sx + x1, top)
    props = [
        f'(property "Reference" {q(p["ref"])} (at {fmt(ref_xy[0])} {fmt(ref_xy[1])} 0) (effects (font (size 1.27 1.27)) (justify left)))',
        f'(property "Value" {q(p["value"])} (at {fmt(val_xy[0])} {fmt(val_xy[1])} 0) (effects (font (size 1.27 1.27)) (justify left)))',
        f'(property "Footprint" {q(fp)} (at {fmt(sx)} {fmt(sy)} 0) {FONT_HIDE})',
        f'(property "Datasheet" "" (at {fmt(sx)} {fmt(sy)} 0) {FONT_HIDE})',
        f'(property "Description" {q(s["desc"])} (at {fmt(sx)} {fmt(sy)} 0) {FONT_HIDE})',
    ]
    if p["lcsc"]:
        props.append(f'(property "LCSC" {q(p["lcsc"])} (at {fmt(sx)} {fmt(sy)} 0) {FONT_HIDE})')
    if p["mpn"]:
        props.append(f'(property "MPN" {q(p["mpn"])} (at {fmt(sx)} {fmt(sy)} 0) {FONT_HIDE})')
    pin_uuids = " ".join(f'(pin {q(num)} (uuid {q(uid("pin", p["ref"], num))}))' for (num, _, _), *_ in s["pins"])
    yesno = lambda b: "yes" if b else "no"
    return (f'(symbol (lib_id {q("panicor:" + p["symbol"])}) (at {fmt(sx)} {fmt(sy)} {rot}) (unit 1) '
            f'(exclude_from_sim no) (in_bom {yesno(p["bom"])}) (on_board {yesno(p["board"])}) (dnp no) '
            f'(fields_autoplaced yes) (uuid {q(u)}) ' + " ".join(props) + f" {pin_uuids} "
            f'(instances (project "panicor" (path {q("/" + root)} (reference {q(p["ref"])}) (unit 1)))))')


def write_schematic():
    root = uid("root")
    items = []
    for p in design.PARTS:
        items.append(placed_symbol(p, root))
        sx, sy, rot = PLACE[p["ref"]]
        for (num, _, ptype), x, y, ang in SYMBOLS[p["symbol"]]["pins"]:
            if num not in p["pins"]:
                raise SystemExit(f"{p['ref']}: pin {num} missing in design.py")
            net = p["pins"][num]
            wx, wy, wang = pin_world(x, y, ang, sx, sy, rot)
            if net:
                items.append(label(net, wx, wy, (wang + 180) % 360))
            elif ptype != NC:
                items.append(f"(no_connect (at {fmt(wx)} {fmt(wy)}) (uuid {q(uid('nc', p['ref'], num))}))")
        extra = set(p["pins"]) - {num for (num, _, _), *_ in SYMBOLS[p["symbol"]]["pins"]}
        if extra:
            raise SystemExit(f"{p['ref']}: pins {extra} not in symbol {p['symbol']}")
    used = sorted({p["symbol"] for p in design.PARTS})
    libs = "\n".join(lib_symbol(n, "panicor:") for n in used)
    notes = [
        ("panicor USB-A dongle. Pin map = firmware/main/board.h. Generated by hardware/gen/gen_sch.py from design.py; edit design.py, not this file.", 20.32, 20.32),
        ("BNO085: SPI mode = PS1 high + PS0/WAKE high through reset (R8). ENV_SCL/SDA pulled up although unused (datasheet note 7).", 274.32, 40.64),
        ("Device key: P-256 in an eFuse key block of the ESP32-H2 (ECDSA peripheral); no secure element.", 274.32, 205.74),
        ("Test pads: EN, BOOT (IO9, hold low at reset = ROM download; IO8 pulled up by R11), UART0, TAMPER (switch to GND), GND, 3V3.", 20.32, 195.58),
    ]
    for text, x, y in notes:
        items.append(f"(text {q(text)} (exclude_from_sim no) (at {fmt(x)} {fmt(y)} 0) "
                     f"(effects (font (size 1.27 1.27)) (justify left bottom)) (uuid {q(uid('text', text))}))")
    sch = (f'(kicad_sch (version 20250114) (generator "panicor-gen") (generator_version "9.0") (uuid {q(root)}) (paper "A3")\n'
           f'(title_block (title "panicor - USB-A motion dongle") (date "2026-11-26") (rev "0.2") '
           f'(comment 1 "ESP32-H2-MINI-1-H4S, BNO085 (SPI)") (comment 2 "Review before fabrication"))\n'
           f"(lib_symbols\n{libs}\n)\n" + "\n".join(items) +
           '\n(sheet_instances (path "/" (page "1")))\n(embedded_fonts no)\n)\n')
    with open(os.path.join(HW, "panicor.kicad_sch"), "w") as f:
        f.write(sch)
    return root


if __name__ == "__main__":
    write_symbol_library()
    write_schematic()
    print("wrote lib/panicor.kicad_sym and panicor.kicad_sch")
