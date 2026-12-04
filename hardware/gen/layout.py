"""panicor board layout data: outline, placement, hand-routed copper, tamper mesh geometry.

Plain Python (no KiCad): gen_pcb.py builds the board from it, check_place.py checks it
without KiCad. Coordinates in mm, board x axis = stick length, plug at +x, y down (KiCad).
"""

# Board outline: 29.5 x 16.0 mm stick, plug at +x. ESP32-C5-MINI-1 on top, its PCB antenna at
# the tip; the module ends where the plug's courtyard begins, so nothing else is on the top.
# Bottom: under the module's pad field the BNO085 with its crystal and passives (the SPI bus
# is a few vias hidden between the two packages); under the antenna the LDO, its caps, the
# switch-loop connector J2; under the plug the ESD chip and the LED.
# The radio is never used: Espressif's antenna keep-out is dropped (footprint rule area
# removed), the bottom parts, the GND pours and the tamper mesh run under the antenna too.
MX, MY = 62.9, 50.0    # module pad-field centre
X0, X1, Y0, Y1 = MX - 13.85, MX + 15.65, 42.0, 58.0   # courtyards of U1 and J1 just apart
CORNER = 0.8          # tip corners: the module body comes within 0.3 mm of the edges
COPPER_LAYERS = 4
MESH_PAIR = False   # tamper mesh style, see add_mesh()
# ESP32-C5-MINI-1 (15.4 x 21.3 mm, pads 0.85 mm pitch, antenna beyond pins 46-60). Rotation 90:
#   pins 16-30 (IO0 .. IO15, USB) at board x = MX + 7, y = MY - lx: IO8/IO9/IO10 at
#     MY + 2.55/1.7/0.85, USB D-/D+ at MY/MY - 0.85, IO15 at MY - 2.55;
#   pins 1-15 (3V3, IO28, IO2..IO6) at y = MY + 7, x = MX - 5.95 .. MX + 5.95;
#   pins 31-45 (IO23, IO24, .., TX0, RX0, EN) at y = MY - 7, x = MX + 5.95 .. MX - 5.95;
#   pins 46-60 (GND) at x = MX - 7, the antenna from MX - 7.7 to MX - 13.6.
MODULE_X0 = MX - 13.6  # module body (antenna end)
MODULE_X1 = MX + 7.7   # module body ends here (+x); courtyard + 0.3; the plug's courtyard next

TOP, BOTTOM = "F", "B"
# ref: (x, y, rotation, side). check_place.py checks courtyards, board edge and the lengths
# of the BNO085 lines without KiCad.
PLACE = {
    "J1": (X1 + 3.8, 50.0, 0, TOP),          # footprint "PCB Edge" line at local x = -3.8
    "U1": (MX, MY, 90, TOP),
    # --- bottom, under the module's pad field ---
    # BNO085: bus pads 17-20 (MOSI, CS, SCK, MISO) on its +x side face module pins IO15 ..
    # IO8; WAKE (pad 6), NRST (11), INT (14) on its -y row; XI/XO (27/26) on its +y row.
    "U4": (MX + 3.0, 50.8, 0, BOTTOM),
    "Y1": (MX + 3.6, 54.4, 180, BOTTOM),     # 32.768 kHz under XI/XO (180: XI left, no crossing)
    "C9": (MX + 2.9, 56.2, 0, BOTTOM),       # XI load (pad 1 next to Y1 pad 1)
    "C10": (MX + 5.0, 56.2, 0, BOTTOM),      # XO load
    "C6": (MX - 1.0, 52.2, 0, BOTTOM),       # VDD (pad 3)
    "C7": (MX - 0.1, 54.0, 90, BOTTOM),      # VDDIO (pad 28)
    "C8": (MX + 2.6, 47.5, 0, BOTTOM),       # CAP (pad 9); its GND pad next to CLKSEL0 (pad 10)
    "R8": (MX + 0.6, 47.5, 0, BOTTOM),       # WAKE pull-up (pad 6)
    "R2": (MX - 0.9, 50.3, 90, BOTTOM),      # BOOTN pull-up (pad 4)
    "R3": (MX + 6.0, 45.3, 0, BOTTOM),       # ENV_SCL pull-up, east of the INT line to IO24
    "R4": (MX + 6.0, 46.4, 0, BOTTOM),       # ENV_SDA pull-up
    "R9": (MX + 6.15, 54.0, 90, BOTTOM),     # CS pull-up, beyond the bus vias
    "C3": (MX - 4.25, 55.0, 90, BOTTOM),     # 3V3 bulk 22 uF at module pin 3 (MX - 4.25, 57.0)
    "C4": (MX - 2.7, 55.5, 90, BOTTOM),
    "R1": (MX - 5.7, 44.9, 90, BOTTOM),      # EN RC at module pin 45 (MX - 5.95, 43.0)
    "C5": (MX - 4.6, 44.9, 90, BOTTOM),
    "TP1": (MX - 6.1, 52.0, 0, BOTTOM),      # IO28 (module pin 4 at MX - 3.4, 57.0)
    "TP2": (MX - 6.1, 49.8, 0, BOTTOM),
    "TP3": (MX - 6.1, 47.6, 0, BOTTOM),
    # --- bottom, under the antenna ---
    "U3": (MX - 10.7, 47.5, 180, BOTTOM),    # LDO: VIN at -y (C1), VOUT at +y (C2); 3V3 pin 3 near
    "C1": (MX - 10.7, 44.9, 0, BOTTOM),      # LDO input
    "C2": (MX - 11.1, 50.4, 0, BOTTOM),      # LDO output
    # Switch loop J2 (C34 #5): opening at the +y edge
    "J2": (MX - 10.0, 54.72, 180, BOTTOM),
    "R12": (MX - 8.0, 50.5, 90, BOTTOM),
    # --- bottom, under the plug (clear of its holes at x = X1 - 3.1) ---
    "U2": (MX + 9.0, 50.0, 0, BOTTOM),       # ESD, between the module's and the plug's D-/D+
    "D1": (MX + 8.75, 44.2, 90, BOTTOM),     # LED at module pin 31 (IO23, -y edge); bottom side
    "R7": (MX + 10.0, 44.2, 90, BOTTOM),
}
# TP labels on the bottom silk, right of each pad
TP_LABELS = {"TP1": "IO28", "TP2": "GND", "TP3": "3V3"}
TP_LABEL_DX = 2.1
SILK_TEXT = [("B", MX - 10.5, 43.0)]   # "panicor vX" (side, x, y); no room on the top


# Hand-routed, locked copper that Freerouting keeps.
# Tamper mesh leads: module pins 8 (IO4, drives) and 9 (IO5, reads) at (MX, MY+7) and
# (MX+0.85, MY+7) -> vias inside the pad ring -> In2.Cu, where the mesh line starts at the
# stem tip (MESH_TIP_X, MESH_ROOT y -/+ 0.15). "MESH@8" is the net MESH, kept as a separate
# one-pad net in the DSN so the router does not join the ends.
_X = MX - 57.0   # the coordinates below were laid out for MX = 57.0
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
PREROUTED = {k: [(side, [(round(x + _X, 4), y) for x, y in pts]) for side, pts in v] for k, v in PREROUTED.items()}
PREROUTED_VIAS = [(n, (round(x + _X, 4), y)) for n, (x, y) in PREROUTED_VIAS]

# Tamper mesh geometry (gen_pcb.py add_mesh)
MESH_NET = "MESH"
MESH_W = 0.15            # track width (gap = pitch - width)
MESH_PITCH = 0.3         # fine raster
# True: line A plus an interleaved GND line B (tree grid 4 x pitch). False: line A alone on a
# 2 x pitch tree grid, which wraps much closer around the vias; the rest of the region on
# In2 is a GND fill. Each via in the region is a hole either way. (MESH_PAIR is set on top.)
MESH_UNIT = 4 if MESH_PAIR else 2
MESH_CELL = MESH_UNIT * MESH_PITCH
MESH_ROOT = (MX - 0.5, 55.5)
MESH_TIP_X = MESH_ROOT[0] + 2.5 * MESH_PITCH   # stem tip (lead tracks start here)
MESH_X0 = X0 + 0.4             # the whole module including the antenna
MESH_X1 = MODULE_X1 + 0.3      # right of it (under the plug): +3V3 plane on In2
MESH_CLEAR = 0.127 + 0.01
