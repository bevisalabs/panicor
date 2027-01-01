#!/usr/bin/env python3
"""Generate hardware/panicor.kicad_pcb from design.py: footprints, nets, placement, board
outline, GND pours, edge keep-out. Needs KiCad's Python module (pcbnew).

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
from layout import (  # board data, see layout.py
    X0, X1, Y0, Y1, CORNER, COPPER_LAYERS, MESH_PAIR, MX, MY, MODULE_X1, TOP, BOTTOM, PLACE,
    TP_LABELS, TP_LABEL_DX, SILK_TEXT, PREROUTED, PREROUTED_VIAS, MESH_NET, MESH_W, MESH_PITCH, MESH_UNIT,
    MESH_CELL, MESH_ROOT, MESH_TIP_X, MESH_X0, MESH_X1, MESH_CLEAR,
)

HW = os.path.normpath(os.path.join(os.path.dirname(__file__), ".."))
LIB = os.path.join(HW, "lib", "panicor.pretty")
PCB = os.path.join(HW, "panicor.kicad_pcb")
DSN = os.path.join(HW, "panicor.dsn")
NS = uuid.UUID("6f1b8f0e-2c55-4d0e-9a51-7a1c0c8f3a10")  # same as gen_sch.py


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


# 4-layer stack-up: F.Cu signals + GND pour, In1.Cu solid GND plane (no tracks), In2.Cu tamper
# mesh under the whole module (x < MESH_X1) with a GND fill around it, and a GND plane under
# the plug (right of MESH_X1; the LDO sits under the antenna, so no 3V3 plane is needed
# there), B.Cu signals + GND pour. (layer, net, rect or None = whole board)
PLANES = ((pcbnew.In1_Cu, "GND", None), (pcbnew.In2_Cu, "GND", "MESH_RIGHT")) if COPPER_LAYERS == 4 else ()
COPPER = (pcbnew.F_Cu, pcbnew.In1_Cu, pcbnew.In2_Cu, pcbnew.B_Cu) if COPPER_LAYERS == 4 else (pcbnew.F_Cu, pcbnew.B_Cu)


def add_zones(board, nets, outer=True):
    """Inner planes always (Freerouting connects them with vias); outer GND pours only for
    the final board (outer=False for the DSN, so they do not hide routing space)."""
    layers = list(PLANES) + ([(pcbnew.F_Cu, "GND", None), (pcbnew.B_Cu, "GND", None)] if outer else [])
    if outer and COPPER_LAYERS == 4:
        # one In2 GND zone: fills around the tamper mesh line and replaces the plane under
        # the plug (two touching zones of one net and priority would "intersect" in DRC)
        layers = [ly for ly in layers if ly[2] != "MESH_RIGHT"] + [(pcbnew.In2_Cu, "GND", "MESH_AND_RIGHT")]
    for layer, netname, area in layers:
        x0, x1 = {"MESH_RIGHT": (MESH_X1, X1), "MESH_AND_RIGHT": (MESH_X0, X1)}.get(area, (X0, X1))
        poly = [(x0, Y0), (x1, Y0), (x1, Y1), (x0, Y1)]
        z = pcbnew.ZONE(board)
        z.SetLayer(layer)
        z.SetNet(nets[netname])
        z.SetAssignedPriority(0)
        # Solid to SMD pads (reflow/hot air), thermal reliefs only for through-hole pads
        z.SetPadConnection(pcbnew.ZONE_CONNECTION_THT_THERMAL)
        z.SetMinThickness(mm(0.2))
        z.SetThermalReliefGap(mm(0.25))
        z.SetThermalReliefSpokeWidth(mm(0.3))
        z.SetLocalClearance(mm(0.2))
        z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
        zone_outline(z, poly)
        z.SetZoneName(netname)
        board.Add(z)


EDGE_KEEPOUT = 0.35  # > min_copper_edge_clearance (0.3): the DSN carries no edge rule


def add_edge_keepout(board):
    """Rule areas along the outline: no tracks or vias closer than EDGE_KEEPOUT to the edge
    (pads and zone fills are allowed; the zone filler keeps its own edge clearance)."""
    e = EDGE_KEEPOUT
    c = CORNER + e  # the rounded tip corners
    for x0, y0, x1, y1 in ((X0, Y0, X1, Y0 + e), (X0, Y1 - e, X1, Y1), (X0, Y0, X0 + e, Y1), (X1 - e, Y0, X1, Y1),
                           (X0, Y0, X0 + c, Y0 + c), (X0, Y1 - c, X0 + c, Y1)):
        k = pcbnew.ZONE(board)
        k.SetIsRuleArea(True)
        ls = pcbnew.LSET()
        for layer in COPPER:
            ls.AddLayer(layer)
        k.SetLayerSet(ls)
        k.SetDoNotAllowTracks(True)
        k.SetDoNotAllowVias(True)
        k.SetDoNotAllowZoneFills(False)
        k.SetDoNotAllowPads(False)
        k.SetDoNotAllowFootprints(False)
        zone_outline(k, [(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
        k.SetZoneName("edge keep-out")
        board.Add(k)


# A track keep-out on In1.Cu also stops Freerouting from tying GND pads to the plane, so it is
# off; tracks that end up on In1.Cu are reported by gen_pcb.py (inner_layer_report).
GND_PLANE_KEEPOUT = False


def add_gnd_plane_keepout(board):
    """No tracks on In1.Cu: the GND plane stays solid (vias and the fill are allowed)."""
    k = pcbnew.ZONE(board)
    k.SetIsRuleArea(True)
    ls = pcbnew.LSET()
    ls.AddLayer(pcbnew.In1_Cu)
    k.SetLayerSet(ls)
    k.SetDoNotAllowTracks(True)
    k.SetDoNotAllowVias(False)
    k.SetDoNotAllowZoneFills(False)
    k.SetDoNotAllowPads(False)
    k.SetDoNotAllowFootprints(False)
    zone_outline(k, [(X0, Y0), (X1, Y0), (X1, Y1), (X0, Y1)])
    k.SetZoneName("GND plane: no tracks")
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

    for side, x, y in SILK_TEXT:
        text("panicor v0.6", x, y, pcbnew.F_SilkS if side == "F" else pcbnew.B_SilkS, 0.6, side == "B")
    for ref, label in TP_LABELS.items():
        x, y, _, _ = PLACE[ref]
        text(label, x + TP_LABEL_DX, y, pcbnew.B_SilkS, 0.6, True)


def build(outer_pours=True, dsn=False):
    board = pcbnew.BOARD()
    board.SetCopperLayerCount(COPPER_LAYERS)
    # In1 stays "signal" type: with "power" type Freerouting no longer treats the plane as a
    # connection. A track keep-out (add_gnd_plane_keepout) keeps it solid instead.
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
            if num == "" or num not in pin_names:
                continue  # mechanical holes, paste apertures, mounting pads (J2 "MP"): no net
            n = p["pins"].get(num)
            if n == MESH_NET and dsn:
                n = f"{MESH_NET}_{num}"  # both ends of the mesh line: nothing for the router
            # Unused pins get the same per-pin net names as KiCad's schematic netlist.
            # (KiCad escapes "/" in net names as "{slash}").
            pin = pin_names[num].replace("/", "{slash}")
            pad.SetNet(net(n) if n else net(f"unconnected-({p['ref']}-{pin}-Pad{num})"))
        fp.GetField(pcbnew.FIELD_T_DESCRIPTION).SetText(gen_sch.SYMBOLS[p["symbol"]]["desc"])
        fp.GetField(pcbnew.FIELD_T_DATASHEET).SetText("")   # as in the schematic (parity)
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
    add_zones(board, nets, outer_pours)
    add_prerouted(board, lambda name: net(lead_net(name, dsn)))
    add_edge_keepout(board)
    if dsn and COPPER_LAYERS == 4:
        add_mesh_reservation(board)
    if GND_PLANE_KEEPOUT:
        add_gnd_plane_keepout(board)
    add_silk(board)
    return board


def load_with_rules(board):
    """Save, write the project (net classes, rules), reload."""
    pcbnew.SaveBoard(PCB, board)
    gen_pro.write()  # SaveBoard rewrote the project file with defaults
    return pcbnew.LoadBoard(PCB)


# KiCad's DSN export puts every net into one class with width/clearance 0.2 mm instead of the
# project's net classes; tighten it to the "Default" class of gen_pro.py (in um).
DSN_WIDTH_UM, DSN_CLEARANCE_UM = 150, 127
MIN_TRACK_MM = 0.1  # = min_track_width in gen_pro.py (JLCPCB minimum)


def fix_dsn_rules():
    with open(DSN) as f:
        text = f.read()
    n = text.count("(width 200)") + text.count("(clearance 200)")
    if n == 0:
        raise SystemExit("DSN rule layout changed; check fix_dsn_rules()")
    text = text.replace("(width 200)", f"(width {DSN_WIDTH_UM})").replace(
        "(clearance 200)", f"(clearance {DSN_CLEARANCE_UM})")
    with open(DSN, "w") as f:
        f.write(text)
    write_router_rules()


RULES = os.path.join(HW, "panicor.rules")
# Layers Freerouting may not put tracks on (vias still pass): In2 = tamper mesh, In1 = the GND
# plane (it still connects GND pads through vias).
ROUTER_OFF = ("In1.Cu", "In2.Cu")


def write_router_rules():
    """Freerouting rules file (route.sh passes it with -dr). On 4 layers In2.Cu is switched
    off for the router: it is reserved for the tamper mesh; vias still pass through it.
    (An autoroute_settings block inside the DSN makes Freerouting drop the netlist.)"""
    names = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"] if COPPER_LAYERS == 4 else ["F.Cu", "B.Cu"]
    rules = "".join(
        f"    (layer_rule {name} (active {'off' if name in ROUTER_OFF else 'on'})"
        f" (preferred_direction {'horizontal' if i % 2 == 0 else 'vertical'})"
        f" (preferred_direction_trace_costs 1.0) (against_preferred_direction_trace_costs 2.0))\n"
        for i, name in enumerate(names))
    with open(RULES, "w") as f:
        f.write("(rules PCB panicor\n  (snap_angle fortyfive_degree)\n  (autoroute_settings\n"
                "    (fanout off) (autoroute on) (postroute on) (vias on) (via_costs 50)\n"
                "    (plane_via_costs 5) (start_ripup_costs 100) (start_pass_no 1)\n"
                + rules + "  )\n)\n")


STITCH_PITCH = 0.5       # mm, candidate grid
# no stitching under the module: the tamper mesh region (every via is a hole in the mesh)
STITCH_X_MIN = MODULE_X1 + 0.6
STITCH_KEEP = 0.46       # mm from other-net copper: via radius (0.3) + clearance (0.15) + margin
STITCH_PAD_KEEP = 0.5    # mm from any pad edge (no via in or right next to a pad: solder wicking)
STITCH_VIA_PITCH = 0.9   # mm between stitching vias


def _seg_dist(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    L = dx * dx + dy * dy
    t = 0.0 if L == 0 else max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / L))
    cx, cy = ax + t * dx, ay + t * dy
    return ((px - cx) ** 2 + (py - cy) ** 2) ** 0.5


class ClearanceMap:
    """Copper of all nets except `netcode`, for placing vias of that net."""

    def __init__(self, board, netcode):
        self.pads, self.segs, self.vias = [], [], []
        for fp in board.GetFootprints():
            for pad in fp.Pads():
                bb = pad.GetBoundingBox()
                self.pads.append((pcbnew.ToMM(bb.GetLeft()), pcbnew.ToMM(bb.GetTop()), pcbnew.ToMM(bb.GetRight()),
                                  pcbnew.ToMM(bb.GetBottom()), pad.GetNetCode() == netcode))
        for t in board.GetTracks():
            if t.GetClass() == "PCB_VIA":
                c = t.GetPosition()
                self.vias.append((pcbnew.ToMM(c.x), pcbnew.ToMM(c.y), pcbnew.ToMM(t.GetWidth(pcbnew.F_Cu)) / 2,
                                  t.GetNetCode() == netcode))
            elif t.GetNetCode() != netcode:
                a, b = t.GetStart(), t.GetEnd()
                self.segs.append((pcbnew.ToMM(a.x), pcbnew.ToMM(a.y), pcbnew.ToMM(b.x), pcbnew.ToMM(b.y),
                                  pcbnew.ToMM(t.GetWidth()) / 2))

    def free(self, x, y, same_pad_keep=0.35, same_via_pitch=STITCH_VIA_PITCH):
        for l, tp, r, bt, same in self.pads:
            dx, dy = max(l - x, 0, x - r), max(tp - y, 0, y - bt)
            if (dx * dx + dy * dy) ** 0.5 < (same_pad_keep if same else STITCH_PAD_KEEP):
                return False
        for cx, cy, rad, same in self.vias:
            need = same_via_pitch if same else rad + STITCH_KEEP
            if ((x - cx) ** 2 + (y - cy) ** 2) ** 0.5 < need:
                return False
        for ax, ay, bx, by, hw in self.segs:
            if _seg_dist(x, y, ax, ay, bx, by) < hw + STITCH_KEEP:
                return False
        return True

    def add_via(self, board, net, x, y):
        v = pcbnew.PCB_VIA(board)
        v.SetPosition(pt(x, y))
        v.SetWidth(mm(0.6))
        v.SetDrill(mm(0.3))
        v.SetNet(net)
        board.Add(v)
        self.vias.append((x, y, 0.3, True))


EP_VIAS = False      # thermal vias in a QFN exposed pad (bare chip only)


def add_prerouted(board, net):
    def via(name, xy):
        v = pcbnew.PCB_VIA(board)
        v.SetPosition(pt(*xy))
        v.SetWidth(mm(0.6))
        v.SetDrill(mm(0.3))
        v.SetNet(net(name))
        v.SetLocked(True)
        board.Add(v)

    for name, paths in PREROUTED.items():
        for side, pts in paths:
            for a, b in zip(pts, pts[1:]):
                t = pcbnew.PCB_TRACK(board)
                t.SetStart(pt(*a))
                t.SetEnd(pt(*b))
                t.SetWidth(mm(0.15))
                t.SetLayer({"F": pcbnew.F_Cu, "B": pcbnew.B_Cu, "In2": pcbnew.In2_Cu}[side])
                t.SetNet(net(name))
                t.SetLocked(True)
                board.Add(t)
    for name, xy in PREROUTED_VIAS:
        via(name, xy)
    for dx in ((-0.6, 0.6) if EP_VIAS else ()):  # 2 x 2 thermal/GND vias in a QFN exposed pad
        for dy in (-0.6, 0.6):
            via(design.GND, (MX + dx, MY + dy))


# --- Tamper mesh on In2.Cu ----------------------------------------------------------------
# After routing, a spanning tree is grown over the free cells of a 1.2 mm grid (no via, no
# through-hole pad, no In2 track within clearance) from MESH_ROOT. The outline of the tree
# drawn 0.15 mm wide is the mesh line A (net MESH, one open line from the stem tip back to
# it); the outline drawn 0.45 mm wide is the GND line B. Both are 0.15 mm tracks with a
# 0.15 mm gap, so a drill, probe or cut of 0.3 mm or more anywhere in the covered area opens
# A or bridges A to GND. The firmware drives a pattern on one end and reads the other.


def lead_net(name, dsn):
    """'MESH@8' -> 'MESH' on the board, 'MESH_8' (one-pad net) in the DSN."""
    if "@" not in name:
        return name
    base, pin = name.split("@")
    return f"{base}_{pin}" if dsn else base


def add_mesh_reservation(board):
    """DSN only: no vias in the mesh root cell (In2 itself is a power layer in the DSN)."""
    r = MESH_CELL / 2 + 0.1
    for (x0, y0, x1, y1), tracks, vias in (
            ((MESH_ROOT[0] - r, MESH_ROOT[1] - r, MESH_TIP_X - 0.05, MESH_ROOT[1] + r), True, True),):
        k = pcbnew.ZONE(board)
        k.SetIsRuleArea(True)
        ls = pcbnew.LSET()
        ls.AddLayer(pcbnew.In2_Cu)
        k.SetLayerSet(ls)
        k.SetDoNotAllowTracks(tracks)
        k.SetDoNotAllowVias(vias)
        k.SetDoNotAllowZoneFills(False)
        k.SetDoNotAllowPads(False)
        k.SetDoNotAllowFootprints(False)
        zone_outline(k, [(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
        k.SetZoneName("tamper mesh reservation")
        board.Add(k)


def _rect_dist(px, py, l, t, r, b):
    dx, dy = max(l - px, 0, px - r), max(t - py, 0, py - b)
    return (dx * dx + dy * dy) ** 0.5


def _seg_rect_dist(ax, ay, bx, by, l, t, r, b):
    # 0 if the segment crosses the rectangle (sampled), else the closest approach
    n = max(2, int(((bx - ax) ** 2 + (by - ay) ** 2) ** 0.5 / 0.02))
    best = min(_rect_dist(ax + (bx - ax) * k / n, ay + (by - ay) * k / n, l, t, r, b) for k in range(n + 1))
    for cx, cy in ((l, t), (r, t), (l, b), (r, b)):
        best = min(best, _seg_dist(cx, cy, ax, ay, bx, by))
    return best


def _mesh_obstacles(board):
    obs = []
    for t in board.GetTracks():
        if t.GetClass() == "PCB_VIA":
            c = t.GetPosition()
            obs.append(("c", pcbnew.ToMM(c.x), pcbnew.ToMM(c.y), pcbnew.ToMM(t.GetWidth(pcbnew.F_Cu)) / 2))
        elif t.GetLayer() == pcbnew.In2_Cu:
            a, b = t.GetStart(), t.GetEnd()
            obs.append(("s", pcbnew.ToMM(a.x), pcbnew.ToMM(a.y), pcbnew.ToMM(b.x), pcbnew.ToMM(b.y),
                        pcbnew.ToMM(t.GetWidth()) / 2))
    for fp in board.GetFootprints():
        for pad in fp.Pads():
            if pad.IsOnLayer(pcbnew.In2_Cu) or pad.GetDrillSizeX() > 0:
                bb = pad.GetBoundingBox()
                obs.append(("b", pcbnew.ToMM(bb.GetLeft()), pcbnew.ToMM(bb.GetTop()),
                            pcbnew.ToMM(bb.GetRight()), pcbnew.ToMM(bb.GetBottom())))
    return obs


MESH_H = MESH_CELL / 2 - (MESH_PITCH - MESH_W) / 2   # copper of a node reaches +- MESH_H


def _node_free(obs, cx, cy):
    return _rect_free(obs, cx - MESH_H, cy - MESH_H, cx + MESH_H, cy + MESH_H)


def _edge_free(obs, a, b):
    """Corridor between two neighbouring nodes (mm centres)."""
    (ax, ay), (bx, by) = a, b
    if ay == by:
        return _rect_free(obs, min(ax, bx) + MESH_H, ay - MESH_H, max(ax, bx) - MESH_H, ay + MESH_H)
    return _rect_free(obs, ax - MESH_H, min(ay, by) + MESH_H, ax + MESH_H, max(ay, by) - MESH_H)


def _rect_free(obs, l, t, r, b):
    if l < MESH_X0 or r > MESH_X1 - 0.2 or t < Y0 + 0.4 or b > Y1 - 0.4:
        return False
    c = CORNER + EDGE_KEEPOUT   # the rounded tip corners' keep-out boxes (add_edge_keepout)
    if l < X0 + c and (t < Y0 + c or b > Y1 - c):
        return False
    for o in obs:
        if o[0] == "c":
            d = _rect_dist(o[1], o[2], l, t, r, b) - o[3]
        elif o[0] == "s":
            d = _seg_rect_dist(o[1], o[2], o[3], o[4], l, t, r, b) - o[5]
        else:
            d = max(o[1] - r, l - o[3], 0) ** 2 + max(o[2] - b, t - o[4], 0) ** 2
            d = d ** 0.5
        if d < MESH_CLEAR:
            return False
    return True


def _trace_outline(cells):
    """Closed outline (corner lattice points) of a simply connected 4-connected cell set."""
    nxt = {}
    for u, v in cells:
        if (u, v - 1) not in cells:
            nxt[(u + 1, v)] = (u, v)
        if (u, v + 1) not in cells:
            nxt[(u, v + 1)] = (u + 1, v + 1)
        if (u - 1, v) not in cells:
            nxt[(u, v)] = (u, v + 1)
        if (u + 1, v) not in cells:
            nxt[(u + 1, v + 1)] = (u + 1, v)
    start = next(iter(nxt))
    loop, p = [start], nxt[start]
    while p != start:
        loop.append(p)
        p = nxt[p]
    if len(loop) != len(nxt):
        raise SystemExit("tamper mesh: outline is not a single loop")
    return loop


def _open_at_tip(loop, tip_u):
    """Drop the stem-tip edge (both ends at u = tip_u) and return the remaining open path."""
    n = len(loop)
    # merge collinear points
    pts = [loop[i] for i in range(n)
           if not ((loop[i - 1][0] == loop[i][0] == loop[(i + 1) % n][0]) or
                   (loop[i - 1][1] == loop[i][1] == loop[(i + 1) % n][1]))]
    n = len(pts)
    for i in range(n):
        a, b = pts[i], pts[(i + 1) % n]
        if a[0] == b[0] == tip_u and -1 <= min(a[1], b[1]) and max(a[1], b[1]) <= 2:
            return pts[i + 1:] + pts[:i + 1]   # from b around to a
    raise SystemExit("tamper mesh: stem tip not found")


def add_mesh(board):
    obs = _mesh_obstacles(board)
    rx, ry = MESH_ROOT

    def centre(n):
        return (rx + n[0] * MESH_CELL, ry + n[1] * MESH_CELL)

    k = MESH_UNIT
    stem = {(1, 0), (2, 0)}   # fine cells from the root to the tip (lead tracks start there)
    free = {(i, j) for i in range(-40, 41) for j in range(-40, 41)
            if (i, j) == (0, 0) or ((k * i, k * j) not in stem and _node_free(obs, *centre((i, j))))}
    # depth-first spanning tree that keeps going straight while it can (long meanders)
    tree, seen = [], {(0, 0)}
    stack = [((0, 0), (-1, 0))]
    dirs = ((-1, 0), (0, -1), (0, 1), (1, 0))
    while stack:
        node, d = stack[-1]
        for e in [d] + [e for e in dirs if e != d]:
            nb = (node[0] + e[0], node[1] + e[1])
            if nb in free and nb not in seen and _edge_free(obs, centre(node), centre(nb)):
                seen.add(nb)
                tree.append((node, nb))
                stack.append((nb, e))
                break
        else:
            stack.pop()
    # Raster of the outlines (fine cells of MESH_PITCH; node (i, j) = cell (k i, k j)):
    # line A = outline of the tree one cell wide, line B (pair only) = three cells wide.
    a_cells, b_cells = set(stem), set()
    for i, j in seen:
        a_cells.add((k * i, k * j))
        b_cells.update((k * i + du, k * j + dv) for du in (-1, 0, 1) for dv in (-1, 0, 1))
    for (i, j), (m, n) in tree:
        if m != i:
            u = k * min(i, m)
            a_cells.update((u + du, k * j) for du in range(1, k))
            b_cells.update((u + 2, k * j + dv) for dv in (-1, 0, 1))
        else:
            v = k * min(j, n)
            a_cells.update((k * i, v + dv) for dv in range(1, k))
            b_cells.update((k * i + du, v + 2) for du in (-1, 0, 1))
    b_cells.update({(2, -1), (2, 0), (2, 1)})

    def to_mm(c):
        return (round(rx + MESH_PITCH * c[0] - MESH_PITCH / 2, 4), round(ry + MESH_PITCH * c[1] - MESH_PITCH / 2, 4))

    mesh, gnd = board.FindNet(MESH_NET), board.FindNet(design.GND)
    length = {}
    for cells, net in ((a_cells, mesh),) + (((b_cells, gnd),) if MESH_PAIR else ()):
        path = [to_mm(c) for c in _open_at_tip(_trace_outline(cells), 3)]
        if net is gnd:   # the GND line is tied at its first end; pull the free end back
            (ax, ay), (bx, by) = path[-2], path[-1]
            L = ((bx - ax) ** 2 + (by - ay) ** 2) ** 0.5
            path[-1] = (bx - (bx - ax) * 0.2 / L, by - (by - ay) * 0.2 / L)
        total = 0.0
        for a, b in zip(path, path[1:]):
            t = pcbnew.PCB_TRACK(board)
            t.SetStart(pt(*a))
            t.SetEnd(pt(*b))
            t.SetWidth(mm(MESH_W))
            t.SetLayer(pcbnew.In2_Cu)
            t.SetNet(net)
            t.SetLocked(True)
            board.Add(t)
            total += ((b[0] - a[0]) ** 2 + (b[1] - a[1]) ** 2) ** 0.5
        length[net.GetNetname()] = round(total, 1)
    h = MESH_H
    region = sum(1 for i in range(-40, 41) for j in range(-40, 41)
                 if MESH_X0 <= rx + i * MESH_CELL - h and rx + i * MESH_CELL + h <= MESH_X1 - 0.2
                 and Y0 + 0.4 <= ry + j * MESH_CELL - h and ry + j * MESH_CELL + h <= Y1 - 0.4)
    return {"style": "A+GND pair" if MESH_PAIR else "single line", "cells": f"{len(seen)}/{region}",
            "covered_mm2": round(len(seen) * MESH_CELL ** 2, 1), "line_mm": length,
            "free_not_reached": len(free) - len(seen)}


def add_stitching(board, gnd):
    """GND vias on a grid wherever no other copper is near, tying the top and bottom pours
    together (the pours alone leave islands between the tracks)."""
    cm = ClearanceMap(board, gnd.GetNetCode())
    edge = 0.3 + 0.3 + 0.1
    placed = 0
    y = Y0 + edge
    while y <= Y1 - edge + 1e-9:
        x = STITCH_X_MIN
        while x <= X1 - edge - 8.0:   # not under the USB plug
            if cm.free(x, y):
                cm.add_via(board, gnd, x, y)
                placed += 1
            x += STITCH_PITCH
        y += STITCH_PITCH
    return placed


def fix_plane_connections(board):
    """After a fill: a via into every outer GND pour fragment that has none, and a via to the
    plane at every dangling GND track end. Returns the number of vias added."""
    added = 0
    gnd = board.FindNet(design.GND)
    cm = ClearanceMap(board, gnd.GetNetCode())
    gvias = [pcbnew.VECTOR2I(t.GetPosition()) for t in board.GetTracks()
             if t.GetClass() == "PCB_VIA" and t.GetNetCode() == gnd.GetNetCode()]
    edge = 0.7
    for z in board.Zones():
        if z.GetIsRuleArea() or z.GetNetCode() != gnd.GetNetCode() or z.GetLayer() not in (pcbnew.F_Cu, pcbnew.B_Cu):
            continue
        polys = z.GetFilledPolysList(z.GetLayer())
        for i in range(polys.OutlineCount()):
            if any(polys.Contains(v, i) for v in gvias):
                continue
            bb = polys.Outline(i).BBox()
            x0, y0, x1, y1 = (pcbnew.ToMM(bb.GetLeft()), pcbnew.ToMM(bb.GetTop()),
                              pcbnew.ToMM(bb.GetRight()), pcbnew.ToMM(bb.GetBottom()))
            done = False
            # first try clear of the GND pads; if the fragment is too small, right next to one
            for pad_keep in (0.35, 0.0):
                y = max(y0, Y0 + edge)
                while y <= min(y1, Y1 - edge) and not done:
                    x = max(x0, STITCH_X_MIN)
                    while x <= min(x1, X1 - edge) and not done:
                        if polys.Contains(pt(x, y), i) and cm.free(x, y, same_pad_keep=pad_keep, same_via_pitch=0.7):
                            cm.add_via(board, gnd, x, y)
                            gvias.append(pt(x, y))
                            added += 1
                            done = True
                        x += 0.1
                    y += 0.1
    for name in (design.GND,):  # the only net with planes (In1, In2 under the plug)
        net = board.FindNet(name)
        cmn = ClearanceMap(board, net.GetNetCode())
        ends = {}
        anchors = []
        for t in board.GetTracks():
            if t.GetNetCode() != net.GetNetCode():
                continue
            if t.GetClass() == "PCB_VIA":
                anchors.append((pcbnew.ToMM(t.GetPosition().x), pcbnew.ToMM(t.GetPosition().y),
                                pcbnew.ToMM(t.GetWidth(pcbnew.F_Cu)) / 2))
                continue
            for e in (t.GetStart(), t.GetEnd()):
                k = (round(pcbnew.ToMM(e.x), 3), round(pcbnew.ToMM(e.y), 3))
                ends[k] = ends.get(k, 0) + 1
        for fp in board.GetFootprints():
            for pad in fp.Pads():
                if pad.GetNetCode() == net.GetNetCode():
                    bb = pad.GetBoundingBox()
                    anchors.append(("box", pcbnew.ToMM(bb.GetLeft()), pcbnew.ToMM(bb.GetTop()),
                                    pcbnew.ToMM(bb.GetRight()), pcbnew.ToMM(bb.GetBottom())))
        for (x, y), n in ends.items():
            if n != 1:
                continue
            anchored = False
            for a in anchors:
                if a[0] == "box":
                    _, l, tp, r, bt = a
                    anchored |= l - 0.01 <= x <= r + 0.01 and tp - 0.01 <= y <= bt + 0.01
                else:
                    anchored |= ((a[0] - x) ** 2 + (a[1] - y) ** 2) ** 0.5 < a[2]   # end inside the via
            if not anchored and cmn.free(x, y, same_pad_keep=0.0, same_via_pitch=0.55):  # hole spacing
                cmn.add_via(board, net, x, y)
                added += 1
    return added


def main():
    ses = None
    if len(sys.argv) == 3 and sys.argv[1] == "--ses":
        ses = sys.argv[2]
    if ses:
        board = load_with_rules(build())
        if not pcbnew.ImportSpecctraSES(board, ses):
            raise SystemExit(f"importing {ses} failed")
        # Freerouting necks tracks down at fine-pitch pads; never below the fab minimum.
        floor = mm(MIN_TRACK_MM)
        for t in board.GetTracks():
            if t.GetClass() == "PCB_TRACK" and t.GetWidth() < floor:
                t.SetWidth(floor)
        if COPPER_LAYERS == 4:
            print("tamper mesh:", add_mesh(board))
        print(f"stitching vias: {add_stitching(board, board.FindNet(design.GND))}")
        pcbnew.ZONE_FILLER(board).Fill(board.Zones())
        print(f"plane fix-up vias: {fix_plane_connections(board)}")
        inner = [(board.GetLayerName(t.GetLayer()), t.GetNetname()) for t in board.GetTracks()
                 if t.GetClass() == "PCB_TRACK" and t.GetLayer() in (pcbnew.In1_Cu, pcbnew.In2_Cu)]
        print("inner_layer_report:", {k: inner.count(k) for k in sorted(set(inner))})
    else:
        # The DSN carries the inner GND plane (reached with vias) but not the outer GND pours,
        # which are added afterwards together with stitching vias.
        if not pcbnew.ExportSpecctraDSN(load_with_rules(build(outer_pours=False, dsn=True)), DSN):
            raise SystemExit("DSN export failed")
        fix_dsn_rules()
        board = load_with_rules(build())
    pcbnew.ZONE_FILLER(board).Fill(board.Zones())
    pcbnew.SaveBoard(PCB, board)
    gen_pro.write()
    print(f"wrote {PCB}" + (f" (routed from {ses})" if ses else f" (unrouted) and {DSN}"))


if __name__ == "__main__":
    main()
