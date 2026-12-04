"""panicor board layout data: outline, placement, hand-routed copper, tamper mesh geometry.

Plain Python (no KiCad): gen_pcb.py builds the board from it, check_place.py checks it
without KiCad. Coordinates in mm, board x axis = stick length, plug at +x, y down (KiCad).
"""

# Board outline: 28.0 x 16.0 mm stick, plug at +x. ESP32-C5-MINI-1U on top at the tip (no
# PCB antenna, so no keep-out); the BNO085 with its crystal and passives on the BOTTOM,
# directly under the module's plug-side pin row, so the SPI bus is a few vias hidden between
# the two packages. LDO, ESD and LED follow the module on top, then the plug.
X0, X1, Y0, Y1 = 49.0, 77.0, 42.0, 58.0
CORNER = 0.8          # tip corners: the module's corner pads come within 0.6 mm of the edge
COPPER_LAYERS = 4
MESH_PAIR = False   # tamper mesh style, see add_mesh()
# ESP32-C5-MINI-1U centre (15.4 x 15.4 mm body, pads 0.85 mm pitch). Rotation 90:
#   pins 16-30 (IO0 .. IO15, USB) at board x = MX + 7, y = MY - lx: IO8/IO9/IO10 at
#     MY + 2.55/1.7/0.85, USB D-/D+ at MY/MY - 0.85, IO15 at MY - 2.55;
#   pins 1-15 (3V3, IO28, IO2..IO6) at y = MY + 7, x = MX - 5.95 .. MX + 5.95;
#   pins 31-45 (IO23, IO24, .., TX0, RX0, EN) at y = MY - 7, x = MX + 5.95 .. MX - 5.95;
#   pins 46-60 (GND) at the tip, x = MX - 7.
MX, MY = 57.0, 50.0
MODULE_X1 = MX + 7.7   # module body ends here (+x)

TOP, BOTTOM = "F", "B"
# ref: (x, y, rotation, side). check_place.py checks courtyards, board edge and the lengths
# of the BNO085 lines without KiCad.
PLACE = {
    "J1": (X1 + 3.8, 50.0, 0, TOP),          # footprint "PCB Edge" line at local x = -3.8
    "U1": (MX, MY, 90, TOP),
    # --- bottom, under the module ---
    # BNO085: bus pads 17-20 (MOSI, CS, SCK, MISO) on its +x side face module pins IO15 ..
    # IO8; WAKE (pad 6), NRST (11), INT (14) on its -y row; XI/XO (27/26) on its +y row.
    "U4": (60.0, 50.8, 0, BOTTOM),
    "Y1": (60.6, 54.4, 180, BOTTOM),         # 32.768 kHz under XI/XO (180: XI left, no crossing)
    "C9": (59.9, 56.2, 0, BOTTOM),           # XI load (pad 1 next to Y1 pad 1)
    "C10": (62.0, 56.2, 0, BOTTOM),          # XO load
    "C6": (56.0, 52.2, 0, BOTTOM),           # VDD (pad 3)
    "C7": (56.9, 54.0, 90, BOTTOM),          # VDDIO (pad 28)
    "C8": (59.6, 47.5, 0, BOTTOM),           # CAP (pad 9); its GND pad next to CLKSEL0 (pad 10)
    "R8": (57.6, 47.5, 0, BOTTOM),           # WAKE pull-up (pad 6)
    "R2": (56.1, 50.3, 90, BOTTOM),          # BOOTN pull-up (pad 4)
    "R3": (63.0, 45.3, 0, BOTTOM),           # ENV_SCL pull-up, east of the INT line to IO24
    "R4": (63.0, 46.4, 0, BOTTOM),           # ENV_SDA pull-up
    "R9": (63.15, 54.0, 90, BOTTOM),        # CS pull-up, beyond the bus vias
    "C3": (52.75, 55.0, 90, BOTTOM),         # 3V3 bulk 22 uF at module pin 3 (52.75, 57.0)
    "C4": (54.3, 55.5, 90, BOTTOM),
    "R1": (51.3, 44.9, 90, BOTTOM),          # EN RC at module pin 45 (51.05, 43.0)
    "C5": (52.4, 44.9, 90, BOTTOM),
    "TP1": (50.9, 52.0, 0, BOTTOM),          # IO28 (module pin 4 at 53.6, 57.0)
    "TP2": (50.9, 49.8, 0, BOTTOM),
    "TP3": (50.9, 47.6, 0, BOTTOM),
    # --- top, after the module ---
    "U2": (67.2, 50.0, 0, TOP),              # ESD: I/O1 (D-) at y - 0.95, I/O2 (D+) at y + 0.95
    "U3": (67.2, 46.3, 180, TOP),            # LDO: VIN east (plug), VOUT west (module)
    "D1": (66.5, 43.4, 0, TOP),              # LED at module pin 31 (IO23, -y edge)
    "R7": (68.6, 43.4, 90, TOP),
    # --- bottom, after the module ---
    "C1": (68.4, 46.0, 90, BOTTOM),          # LDO input, under U3 VIN
    "C2": (66.2, 46.0, 90, BOTTOM),          # LDO output, under U3 VOUT
    # Switch loop J2 (C34 #5): opening at the +y edge, clear of the plug's holes (x > 72.1)
    "J2": (68.2, 54.72, 180, BOTTOM),
    "R12": (66.3, 50.0, 90, BOTTOM),
}
# TP labels on the bottom silk, right of each pad
TP_LABELS = {"TP1": "IO28", "TP2": "GND", "TP3": "3V3"}
TP_LABEL_DX = 2.1


# Hand-routed, locked copper that Freerouting keeps.
# Tamper mesh leads: module pins 8 (IO4, drives) and 9 (IO5, reads) at (MX, MY+7) and
# (MX+0.85, MY+7) -> vias inside the pad ring -> In2.Cu, where the mesh line starts at the
# stem tip (MESH_TIP_X, MESH_ROOT y -/+ 0.15). "MESH@8" is the net MESH, kept as a separate
# one-pad net in the DSN so the router does not join the ends.
PREROUTED = {        # net: [(layer, [points])]; locked copper Freerouting keeps
    "MESH@8": [("F", [(57.0, 57.0), (57.0, 55.5), (57.85, 55.1)]), ("In2", [(57.25, 55.35), (57.85, 55.1)])],
    "MESH@9": [("F", [(57.85, 57.0), (57.85, 55.9)]), ("In2", [(57.25, 55.65), (57.85, 55.9)])],
    # 32.768 kHz crystal, bottom: BNO pads 27 XI (58.75, 52.46) / 26 XO (59.25, 52.46) ->
    # Y1 pads (59.35 / 61.85, 54.4) -> load caps C9 / C10 (pad 1 at 59.42 / 61.52, 56.2).
    # XI turns west of XO, XO runs east under the BNO's NC pads 21-24 (no crossing).
    "BNO_XI": [("B", [(58.75, 52.46), (58.75, 53.3), (59.35, 53.9), (59.35, 56.0), (59.42, 56.2)])],
    "BNO_XO": [("B", [(59.25, 52.46), (59.25, 53.1), (61.5, 53.1), (61.85, 53.45), (61.85, 56.0),
                      (61.52, 56.2)])],
    # GND pad 25 is boxed in by the XO track: tied under the sensor body to GND pad 10
    # (CLKSEL0), which leaves on the -y side next to C8's GND pad.
    "GND": [("B", [(59.75, 52.46), (59.75, 49.14)])],
} if COPPER_LAYERS == 4 else {}
PREROUTED_VIAS = [("MESH@8", (57.85, 55.1)), ("MESH@9", (57.85, 55.9))] \
    if COPPER_LAYERS == 4 else []  # [(net, (x, y))]
if COPPER_LAYERS == 4 and MESH_PAIR:   # GND line B: tied to a GND via at its first end
    # (unchecked: the via sits next to C7 on the bottom; move C7 before using the pair)
    PREROUTED["GND"].append(("In2", [(57.25, 55.05), (57.25, 54.1)]))
    PREROUTED_VIAS.append(("GND", (57.25, 54.1)))

# Tamper mesh geometry (gen_pcb.py add_mesh)
MESH_NET = "MESH"
MESH_W = 0.15            # track width (gap = pitch - width)
MESH_PITCH = 0.3         # fine raster
# True: line A plus an interleaved GND line B (tree grid 4 x pitch). False: line A alone on a
# 2 x pitch tree grid, which wraps much closer around the vias; the rest of the region on
# In2 is a GND fill. Each via in the region is a hole either way. (MESH_PAIR is set on top.)
MESH_UNIT = 4 if MESH_PAIR else 2
MESH_CELL = MESH_UNIT * MESH_PITCH
MESH_ROOT = (56.5, 55.5)
MESH_TIP_X = MESH_ROOT[0] + 2.5 * MESH_PITCH   # stem tip (lead tracks start here)
MESH_X0 = X0 + 0.4             # the whole module footprint, tip to MODULE_X1
MESH_X1 = MODULE_X1 + 0.3      # right of it: +3V3 plane on In2
MESH_CLEAR = 0.127 + 0.01
