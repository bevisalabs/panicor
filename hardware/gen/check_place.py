#!/usr/bin/env python3
"""Placement check without KiCad: layout.py + design.py + lib/panicor.pretty.

  python3 hardware/gen/check_place.py

Checks, per board side: courtyard overlaps; pads of different nets closer than the
clearance; pads, courtyards and hand-routed copper (layout.PREROUTED) against the board
outline; hand-routed tracks and vias against pads of other nets. Prints the straight-line
length of every module <-> BNO085 connection. Exit 1 on a violation.

Not a DRC: no tracks except the hand-routed ones, no zones. Pads are treated as their
bounding boxes (exact for rectangles at multiples of 90 degrees, conservative otherwise).
KiCad conventions: y down; a footprint at rotation r maps a local point (x, y) to
(x cos r + y sin r, -x sin r + y cos r); a bottom footprint is mirrored in y first.
"""
import math
import os
import re
import sys

import design
import layout

HW = os.path.normpath(os.path.join(os.path.dirname(__file__), ".."))
LIB = os.path.join(HW, "lib", "panicor.pretty")
CLEARANCE = 0.127          # gen_pro.py Default net class
EDGE = 0.3                 # min_copper_edge_clearance
TRACK_W = 0.15             # hand-routed track width (gen_pcb.add_prerouted)
VIA_R = 0.3
# Parts whose courtyard may leave the outline: the plug sticks out of the board on purpose;
# the module's courtyard is 0.3 mm around its 15.4 mm body, which fits the 16 mm board.
OUTSIDE_OK = {"J1", "U1"}


def _num(s):
    return [float(v) for v in s.split()]


def load_footprint(name):
    """Pads [(number, x, y, w, h, angle, tht)] and the courtyard box (F.CrtYd)."""
    text = open(os.path.join(LIB, name + ".kicad_mod")).read()
    pads = []
    for m in re.finditer(r'\(pad "([^"]*)" (\w+) (\w+)\s*\(at ([-\d. ]+)\)\s*\(size ([-\d. ]+)\)', text):
        num, kind, shape = m.group(1), m.group(2), m.group(3)
        at, size = _num(m.group(4)), _num(m.group(5))
        x, y, ang = at[0], at[1], (at[2] if len(at) > 2 else 0.0)
        w, h = size
        if shape == "custom":   # custom pads: size of the primitives' bounding box
            rest = text[m.end():text.find("(uuid", m.end())]
            pts = [_num(p) for p in re.findall(r"\(xy ([-\d. ]+)\)", rest)]
            if pts:
                w = max(abs(p[0]) for p in pts) * 2
                h = max(abs(p[1]) for p in pts) * 2
        pads.append((num, x, y, w, h, ang, kind in ("thru_hole", "np_thru_hole")))
    xs, ys = [], []
    for m in re.finditer(r'\(fp_(?:line|rect)\s*\(start ([-\d.]+) ([-\d.]+)\)\s*\(end ([-\d.]+) ([-\d.]+)\)'
                         r'(?:(?!\(fp_).)*?\(layer "F\.CrtYd"\)', text, re.S):
        a = [float(v) for v in m.groups()]
        xs += [a[0], a[2]]
        ys += [a[1], a[3]]
    crt = (min(xs), min(ys), max(xs), max(ys)) if xs else None
    return pads, crt


def place(x, y, rot, side, lx, ly):
    if side == layout.BOTTOM:
        ly = -ly
    r = math.radians(rot)
    return (x + lx * math.cos(r) + ly * math.sin(r), y - lx * math.sin(r) + ly * math.cos(r))


def box_of(cx, cy, w, h, ang):
    a = math.radians(ang)
    hw = (abs(w * math.cos(a)) + abs(h * math.sin(a))) / 2
    hh = (abs(w * math.sin(a)) + abs(h * math.cos(a))) / 2
    return (cx - hw, cy - hh, cx + hw, cy + hh)


def box_gap(a, b):
    dx = max(a[0] - b[2], b[0] - a[2], 0)
    dy = max(a[1] - b[3], b[1] - a[3], 0)
    if dx == 0 and dy == 0:
        return -min(a[2] - b[0], b[2] - a[0], a[3] - b[1], b[3] - a[1])  # overlap depth
    return math.hypot(dx, dy)


def seg_box_gap(p, q, b, n=40):
    return min(box_gap((x, y, x, y), b) for x, y in
               ((p[0] + (q[0] - p[0]) * k / n, p[1] + (q[1] - p[1]) * k / n) for k in range(n + 1)))


def outline_gap(x, y):
    """Distance from a point inside the outline to the edge (negative = outside)."""
    L = layout
    d = min(x - L.X0, L.X1 - x, y - L.Y0, L.Y1 - y)
    r = L.CORNER
    for cx, cy in ((L.X0 + r, L.Y0 + r), (L.X0 + r, L.Y1 - r)):   # rounded tip corners
        if x < cx and (y < cy if cy < (L.Y0 + L.Y1) / 2 else y > cy):
            d = min(d, r - math.hypot(x - cx, y - cy))
    return d


def build():
    parts = {}
    for p in design.PARTS:
        if not p["board"]:
            continue
        x, y, rot, side = layout.PLACE[p["ref"]]
        pads, crt = load_footprint(p["footprint"])
        placed = []
        for num, px, py, w, h, ang, tht in pads:
            cx, cy = place(x, y, rot, side, px, py)
            net = p["pins"].get(num) if num else None
            layers = ("F", "B") if tht else (side,)
            placed.append(dict(ref=p["ref"], num=num, net=net, box=box_of(cx, cy, w, h, ang + rot),
                               layers=layers, c=(cx, cy)))
        cbox = None
        if crt:
            pts = [place(x, y, rot, side, cx, cy) for cx, cy in
                   ((crt[0], crt[1]), (crt[2], crt[1]), (crt[0], crt[3]), (crt[2], crt[3]))]
            cbox = (min(q[0] for q in pts), min(q[1] for q in pts), max(q[0] for q in pts), max(q[1] for q in pts))
        parts[p["ref"]] = dict(side=side, pads=placed, crt=cbox)
    return parts


def main():
    parts = build()
    errors = []
    refs = sorted(parts)
    # courtyards
    for i, a in enumerate(refs):
        for b in refs[i + 1:]:
            A, B = parts[a], parts[b]
            if A["side"] == B["side"] and A["crt"] and B["crt"] and box_gap(A["crt"], B["crt"]) < 0:
                errors.append(f"courtyard overlap {a} / {b} ({box_gap(A['crt'], B['crt']):.2f} mm)")
    for r in refs:
        c = parts[r]["crt"]
        if c and r not in OUTSIDE_OK and min(outline_gap(c[0], c[1]), outline_gap(c[2], c[1]),
                                             outline_gap(c[0], c[3]), outline_gap(c[2], c[3])) < -1e-6:
            errors.append(f"courtyard of {r} outside the board")
    # pads: edge and other-net clearance
    pads = [pd for r in refs for pd in parts[r]["pads"]]
    for pd in pads:
        b = pd["box"]
        g = min(outline_gap(b[0], b[1]), outline_gap(b[2], b[1]), outline_gap(b[0], b[3]), outline_gap(b[2], b[3]))
        if g < EDGE - 1e-6:
            errors.append(f"pad {pd['ref']}.{pd['num']} {g:.2f} mm from the edge")
    for i, a in enumerate(pads):
        for b in pads[i + 1:]:
            if a["ref"] == b["ref"] or not set(a["layers"]) & set(b["layers"]):
                continue
            if a["net"] and a["net"] == b["net"]:
                continue
            g = box_gap(a["box"], b["box"])
            if g < CLEARANCE - 1e-6:
                errors.append(f"pads {a['ref']}.{a['num']} / {b['ref']}.{b['num']} {g:.3f} mm apart")
    # hand-routed copper
    base = {name: name.split("@")[0] for name in layout.PREROUTED}
    for name, paths in layout.PREROUTED.items():
        net = base[name]
        for side, pts in paths:
            if side == "In2":
                continue   # inner layer: only vias and through-hole pads there
            for p, q in zip(pts, pts[1:]):
                for pd in pads:
                    if side not in pd["layers"] or pd["net"] == net:
                        continue
                    g = seg_box_gap(p, q, pd["box"]) - TRACK_W / 2
                    if g < CLEARANCE - 1e-6:
                        errors.append(f"track {name} {p}->{q} {g:.3f} mm from pad {pd['ref']}.{pd['num']}")
                if min(outline_gap(*p), outline_gap(*q)) < EDGE:
                    errors.append(f"track {name} too close to the edge")
    for name, (vx, vy) in layout.PREROUTED_VIAS:
        net = base.get(name, name.split("@")[0])
        for pd in pads:
            if pd["net"] == net:
                continue
            g = box_gap((vx, vy, vx, vy), pd["box"]) - VIA_R
            if g < CLEARANCE - 1e-6:
                errors.append(f"via {name} at ({vx}, {vy}) {g:.3f} mm from pad {pd['ref']}.{pd['num']} "
                              f"({'/'.join(pd['layers'])})")
    # module <-> BNO085 lines (straight-line pad distance; one via each on the board)
    u1 = {pd["num"]: pd for pd in parts["U1"]["pads"]}
    u4 = {pd["num"]: pd for pd in parts["U4"]["pads"]}
    names = {v: k for k, v in design.PARTS[[p["ref"] for p in design.PARTS].index("U1")]["pins"].items() if v}
    print("module pin -> BNO085 pad, straight-line length:")
    for num, pd in sorted(u4.items(), key=lambda kv: int(kv[0])):
        net = pd["net"]
        if net and net.startswith("BNO_") and net in names:
            m = u1[names[net]]
            d = math.hypot(m["c"][0] - pd["c"][0], m["c"][1] - pd["c"][1])
            print(f"  {net:10s} U1.{names[net]:>2s} -> U4.{num:>2s}  {d:4.1f} mm")
    L = layout
    print(f"board {L.X1 - L.X0:.1f} x {L.Y1 - L.Y0:.1f} mm, {L.COPPER_LAYERS} layers, "
          f"{sum(len(parts[r]['pads']) for r in refs)} pads, {len(refs)} footprints")
    for e in errors:
        print("ERROR:", e)
    print(f"{len(errors)} violations")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
