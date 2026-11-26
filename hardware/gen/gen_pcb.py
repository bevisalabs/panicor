#!/usr/bin/env python3
"""Generate hardware/panicor.kicad_pcb from design.py: footprints, nets, placement, board
outline, GND pours, antenna keep-out. Needs KiCad's Python module (pcbnew).

  python3 hardware/gen/gen_pcb.py            place only (unrouted), export panicor.dsn
  python3 hardware/gen/gen_pcb.py --ses F    place and import a routed Specctra session F

Routing is done outside (Freerouting on panicor.dsn, or interactively in KiCad); see
hardware/README.md. Coordinates in mm, board x axis = stick length, plug at +x.
"""
import os
import sys
import uuid

import pcbnew

import design
import gen_pro
import gen_sch

HW = os.path.normpath(os.path.join(os.path.dirname(__file__), ".."))
LIB = os.path.join(HW, "lib", "panicor.pretty")
PCB = os.path.join(HW, "panicor.kicad_pcb")
DSN = os.path.join(HW, "panicor.dsn")
NS = uuid.UUID("6f1b8f0e-2c55-4d0e-9a51-7a1c0c8f3a10")  # same as gen_sch.py

# Board outline: 39.4 x 15.2 mm stick, plug at +x, module antenna at the tip (-x).
X0, X1, Y0, Y1 = 49.0, 88.4, 42.4, 57.6
CORNER = 1.5
# ESP32-H2-MINI-1 centre. Rotation 90: antenna (local -y) at -x, pins 12-24 (IO4/5/10/11/12/22,
# the BNO085 signals) face +x, pins 25-35 (USB, UART) the -y edge, pins 1-11 the +y edge.
MX, MY = 60.0, 50.0

TOP, BOTTOM = "F", "B"
# ref: (x, y, rotation, side)
PLACE = {
    "J1": (X1 + 3.8, 50.0, 0, TOP),          # footprint "PCB Edge" line at local x = -3.8
    "U1": (MX, MY, 90, TOP),
    # Region B (BNO085 and its parts) next to the module's pins 12-24
    "U4": (70.0, 50.0, 180, TOP),
    "Y1": (70.0, 54.6, 0, TOP),
    "C9": (67.3, 54.6, 90, TOP),
    "C10": (72.7, 54.6, 90, TOP),
    "C6": (74.0, 48.6, 90, TOP),
    "C7": (74.0, 51.4, 90, TOP),
    "R8": (67.2, 45.9, 90, TOP),
    "R9": (68.4, 45.9, 90, TOP),
    "R10": (69.6, 45.9, 90, TOP),
    "R2": (70.8, 45.9, 90, TOP),
    "C8": (72.0, 45.9, 90, TOP),
    "R3": (67.2, 43.8, 90, TOP),
    "R4": (68.4, 43.8, 90, TOP),
    "R11": (69.6, 43.8, 90, TOP),
    "D1": (71.6, 43.8, 0, TOP),
    "R7": (74.2, 43.8, 0, TOP),
    # Region A (power, ESD) between sensor and plug
    "U3": (77.5, 46.0, 90, TOP),
    "C1": (80.0, 45.0, 90, TOP),
    "C2": (80.0, 47.0, 90, TOP),
    "U2": (77.5, 54.0, 90, TOP),
    # Bottom side under the module, next to pins 1-8 (3V3, EN): hand-solder with an iron
    "C3": (57.0, 55.8, 0, BOTTOM),
    "C4": (60.0, 55.8, 0, BOTTOM),
    "R1": (62.0, 55.8, 0, BOTTOM),
    "C5": (64.0, 55.8, 0, BOTTOM),
    # Test pads, bottom side, two rows clear of the antenna
    **{f"TP{i + 1}": (56.0 + (i % 4) * 2.2, 44.0 if i < 4 else 46.4, 0, BOTTOM) for i in range(8)},
}
TP_LABELS = {"TP1": "EN", "TP2": "IO9", "TP3": "TX", "TP4": "RX", "TP5": "GND", "TP6": "TMP", "TP7": "GND",
             "TP8": "3V3"}

# Module antenna (local y -10.75 .. -5.6 -> board x): no copper beneath it
ANTENNA_X = (X0, MX - 5.6)


def mm(v):
    return pcbnew.FromMM(v)


def pt(x, y):
    return pcbnew.VECTOR2I(mm(x), mm(y))


def sym_uuid(ref):
    return str(uuid.uuid5(NS, "sym/" + ref))


def add_outline(board):
    def seg(a, b):
        s = pcbnew.PCB_SHAPE(board)
        s.SetShape(pcbnew.SHAPE_T_SEGMENT)
        s.SetStart(pt(*a))
        s.SetEnd(pt(*b))
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(mm(0.1))
        board.Add(s)

    def arc(start, mid, end):
        s = pcbnew.PCB_SHAPE(board)
        s.SetShape(pcbnew.SHAPE_T_ARC)
        s.SetArcGeometry(pt(*start), pt(*mid), pt(*end))
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(mm(0.1))
        board.Add(s)

    r = CORNER
    k = r * (1 - 0.70710678)
    seg((X0 + r, Y0), (X1, Y0))
    seg((X1, Y0), (X1, Y1))
    seg((X1, Y1), (X0 + r, Y1))
    arc((X0 + r, Y1), (X0 + k, Y1 - k), (X0, Y1 - r))
    seg((X0, Y1 - r), (X0, Y0 + r))
    arc((X0, Y0 + r), (X0 + k, Y0 + k), (X0 + r, Y0))


def zone_outline(z, pts):
    o = z.Outline()
    o.NewOutline()
    for x, y in pts:
        o.Append(mm(x), mm(y))


def add_zones(board, gnd):
    inset = 0.0
    poly = [(X0 + inset, Y0 + inset), (X1 - inset, Y0 + inset), (X1 - inset, Y1 - inset), (X0 + inset, Y1 - inset)]
    for layer, prio in ((pcbnew.F_Cu, 0), (pcbnew.B_Cu, 0)):
        z = pcbnew.ZONE(board)
        z.SetLayer(layer)
        z.SetNet(gnd)
        z.SetAssignedPriority(prio)
        z.SetPadConnection(pcbnew.ZONE_CONNECTION_THERMAL)
        z.SetMinThickness(mm(0.2))
        z.SetThermalReliefGap(mm(0.25))
        z.SetThermalReliefSpokeWidth(mm(0.3))
        z.SetLocalClearance(mm(0.2))
        z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
        zone_outline(z, poly)
        z.SetZoneName("GND")
        board.Add(z)
    # Antenna keep-out on both layers
    k = pcbnew.ZONE(board)
    k.SetIsRuleArea(True)
    ls = pcbnew.LSET()
    ls.AddLayer(pcbnew.F_Cu)
    ls.AddLayer(pcbnew.B_Cu)
    k.SetLayerSet(ls)
    k.SetDoNotAllowTracks(True)
    k.SetDoNotAllowVias(True)
    k.SetDoNotAllowZoneFills(True)
    k.SetDoNotAllowPads(False)
    k.SetDoNotAllowFootprints(False)
    zone_outline(k, [(ANTENNA_X[0], Y0), (ANTENNA_X[1], Y0), (ANTENNA_X[1], Y1), (ANTENNA_X[0], Y1)])
    k.SetZoneName("antenna keep-out")
    board.Add(k)


def add_silk(board):
    def text(s, x, y, layer, size=0.8, mirror=False):
        t = pcbnew.PCB_TEXT(board)
        t.SetText(s)
        t.SetPosition(pt(x, y))
        t.SetLayer(layer)
        t.SetTextSize(pcbnew.VECTOR2I(mm(size), mm(size)))
        t.SetTextThickness(mm(0.12))
        t.SetMirrored(mirror)
        board.Add(t)

    text("panicor v0.2", 77.5, 50.0, pcbnew.F_SilkS, 0.7)
    for ref, label in TP_LABELS.items():
        x, y, _, _ = PLACE[ref]
        # first row labelled above, second row below
        text(label, x, y - 1.6 if y < 45 else y + 1.6, pcbnew.B_SilkS, 0.6, True)
    text("panicor v0.2", 76.0, 47.0, pcbnew.B_SilkS, 0.7, True)
    text("review before fab", 76.0, 53.0, pcbnew.B_SilkS, 0.7, True)


def build():
    board = pcbnew.BOARD()
    board.SetCopperLayerCount(2)
    nets = {}

    def net(name):
        if name not in nets:
            nets[name] = pcbnew.NETINFO_ITEM(board, name)
            board.Add(nets[name])
        return nets[name]

    for n in design.nets():
        net(n)
    for p in design.PARTS:
        if not p["board"]:
            continue
        x, y, rot, side = PLACE[p["ref"]]
        fp = pcbnew.FootprintLoad(LIB, p["footprint"])
        if fp is None:
            raise SystemExit(f"footprint {p['footprint']} not found")
        fp.SetFPID(pcbnew.LIB_ID("panicor", p["footprint"]))
        fp.SetReference(p["ref"])
        fp.SetValue(p["value"])
        fp.SetPath(pcbnew.KIID_PATH("/" + sym_uuid(p["ref"])))
        fp.SetSheetname("Root")
        fp.SetSheetfile("panicor.kicad_sch")
        if not p["bom"]:
            fp.SetExcludedFromBOM(True)
            fp.SetExcludedFromPosFiles(True)
        board.Add(fp)
        fp.SetPosition(pt(x, y))
        if side == BOTTOM:
            fp.SetLayerAndFlip(pcbnew.B_Cu)
        fp.SetOrientationDegrees(rot)
        pin_names = {num: name for (num, name, _), *_ in gen_sch.SYMBOLS[p["symbol"]]["pins"]}
        for pad in fp.Pads():
            num = pad.GetNumber()
            if num == "":
                continue  # mechanical holes / paste apertures
            n = p["pins"].get(num)
            # Unused pins get the same per-pin net names as KiCad's schematic netlist.
            pad.SetNet(net(n) if n else net(f"unconnected-({p['ref']}-{pin_names[num]}-Pad{num})"))
        fp.GetField(pcbnew.FIELD_T_DESCRIPTION).SetText(gen_sch.SYMBOLS[p["symbol"]]["desc"])
        for key in ("lcsc", "mpn"):
            if p[key]:
                fp.SetField(key.upper(), p[key])
                fld = fp.GetField(key.upper())
                fld.SetVisible(False)
                fld.SetLayer(pcbnew.F_Fab)
        # Dense board: designators on the fab layer (assembly drawing), not on silk.
        ref = fp.Reference()
        ref.SetLayer(pcbnew.B_Fab if side == BOTTOM else pcbnew.F_Fab)
        ref.SetTextSize(pcbnew.VECTOR2I(mm(0.5), mm(0.5)))
        ref.SetTextThickness(mm(0.08))
        ref.SetPosition(pt(x, y))
        fp.Value().SetVisible(False)
    add_outline(board)
    add_zones(board, nets[design.GND])
    add_silk(board)
    return board


def main():
    ses = None
    if len(sys.argv) == 3 and sys.argv[1] == "--ses":
        ses = sys.argv[2]
    board = build()
    pcbnew.SaveBoard(PCB, board)
    gen_pro.write()  # SaveBoard rewrote the project file with defaults
    board = pcbnew.LoadBoard(PCB)  # now with the project's net classes and rules
    if ses:
        if not pcbnew.ImportSpecctraSES(board, ses):
            raise SystemExit(f"importing {ses} failed")
    else:
        if not pcbnew.ExportSpecctraDSN(board, DSN):
            raise SystemExit("DSN export failed")
    pcbnew.ZONE_FILLER(board).Fill(board.Zones())
    pcbnew.SaveBoard(PCB, board)
    gen_pro.write()
    print(f"wrote {PCB}" + (f" (routed from {ses})" if ses else f" (unrouted) and {DSN}"))


if __name__ == "__main__":
    main()
