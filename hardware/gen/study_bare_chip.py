"""Study (not a generator): bare ESP32-C5HF4 placement attempt for bare-chip-evaluation.md: courtyard boxes (KiCad sizes), both sides.

Board x = 0 at the tip, plug at +x; y = 0 .. W. Prints overlaps and the board size.
Run: python3 hardware/gen/study_bare_chip.py
Courtyards (KiCad 10 library, IPC nominal): 0402 1.86 x 0.96, 0603 2.96 x 1.46,
QFN-48 6x6 P0.4 7.0 x 7.0 (approx.), 2016 crystal 2.6 x 2.2, 3215 crystal 4.0 x 2.3,
SOT-23-5/6 4.1 x 3.4, LGA-28 5.96 x 4.5, JST SH 2P horizontal 5.8 x 6.56, TP 2 x 2.
"""
W = 15.2
L = 22.0          # board length (tip to plug edge)
J1_CRT = L - 7.6  # plug courtyard starts here (top)

R04 = (1.86, 0.96)
R06 = (2.96, 1.46)
SOT = (4.1, 3.4)


def rot(s):
    return (s[1], s[0])


top = {
    # chip, rotated: pins 13-24 (GPIO6-10, UART, USB) face the plug, pins 1-12 (power,
    # 48 MHz crystal, CHIP_PU) face the tip, 37-48 (VDDA, RF, GPIO27/28) the -y edge.
    "U1 C5HF4 QFN48": ((8.0, 7.6), (7.0, 7.0)),
    "Y2 48MHz 2016": ((2.0, 6.3), (2.2, 2.6)),
    "C_xl1": ((1.5, 3.9), R04), "C_xl2": ((1.5, 8.85), R04),
    "L_xtal 24nH": ((3.5, 9.6), rot(R04)),
    "C_pst1 1u": ((1.5, 10.6), R04),          # VDDPST1 pin 8 (left side)
    "C_chippu 1u": ((1.5, 12.0), R04), "R_chippu 10k": ((1.5, 13.4), R04),
    "C_a6/7 1u": ((3.5, 2.6), rot(R04)),      # VDDA6/7 pins 1/3 (left, -y end)
    "C_a8 100n": ((1.5, 2.5), R04),
    "C_10u": ((6.0, 1.6), rot(R06)),          # VDDA bulk at the -y edge
    "L_a1": ((8.0, 1.0), R04), "C_a1": ((8.0, 2.3), R04),   # VDDA1/2 LC filters, -y side
    "L_a2": ((10.3, 1.0), R04), "C_a2": ((10.3, 2.3), R04),
    "C_a3-5 100n": ((12.4, 1.1), rot(R04)), "C_a3-5b": ((13.5, 1.1), rot(R04)),
    "C_pst3 100n": ((12.4, 3.4), rot(R04)),   # VDDPST3 pin 39
    "C_pst2 100n": ((12.4, 12.0), rot(R04)),  # VDDPST2 pin 24 (plug side, +y end)
    "R_dn 22": ((12.6, 6.9), R04), "R_dp 22": ((12.6, 8.2), R04),
    # J1: courtyard from J1_CRT to beyond the edge; only its start matters here
    "J1 plug (courtyard)": (((J1_CRT + L + 7.6) / 2, 7.6), (L + 7.6 - J1_CRT, 14.3)),
}

bot = {
    # BNO085 cluster under the chip (as on the module board: pads 17-20 toward the plug)
    "U4 BNO085": ((8.2, 6.6), (5.96, 4.5)),
    "Y1 32k 3215": ((8.8, 10.2), (4.0, 2.3)),
    "C9": ((8.1, 12.0), R04), "C10": ((10.2, 12.0), R04),
    "C6": ((4.2, 8.0), R04), "C7": ((5.5, 9.8), rot(R04)),
    "C8": ((8.2, 3.3), R04), "R8": ((6.2, 3.3), R04),
    "R2": ((4.7, 6.1), rot(R04)), "R3": ((10.6, 3.0), R04), "R4": ((10.6, 1.9), R04),
    "R9": ((13.3, 6.0), rot(R04)),
    # power, reset, test pads, switch loop toward the tip
    "U3 LDO": ((2.3, 3.0), rot(SOT)),
    "C1": ((0.95, 6.4), rot(R04)), "C2": ((2.2, 6.4), rot(R04)),
    "C3 10u 0603": ((3.7, 14.3), R06),         # module board's 22 uF bulk -> 3V3 entrance
    "C4": ((4.7, 11.8), rot(R04)),
    "R1 EN": ((6.2, 14.2), R04), "C5 EN": ((6.4, 12.4), rot(R04)),
    "TP1": ((1.2, 9.0), (2.0, 2.0)), "TP2": ((1.2, 11.1), (2.0, 2.0)),
    "TP3": ((1.2, 13.2), (2.0, 2.0)),
    "J2 SH 2P (+y edge)": ((J1_CRT - 0.2, 11.92), (5.8, 6.56)),
    "R12": ((8.6, 13.9), rot(R04)),
    # under the plug (clear of its holes at x = L - 3.1)
    "U2 ESD": ((J1_CRT + 1.1, 5.0), rot(SOT)),
    "D1 LED": ((J1_CRT + 1.2, 1.2), R06), "R7": ((J1_CRT - 1.8, 1.4), R04),
}
holes_bot = [  # plug holes (copper on both sides): (x0, y0, x1, y1)
    (L - 3.1 - 1.75, 7.6 - 5.7 - 0.95, L - 3.1 + 1.75, 7.6 - 5.7 + 0.95),
    (L - 3.1 - 1.75, 7.6 + 5.7 - 0.95, L - 3.1 + 1.75, 7.6 + 5.7 + 0.95),
    (L - 3.1 - 0.55, 7.6 - 2.3 - 0.55, L - 3.1 + 0.55, 7.6 - 2.3 + 0.55),
    (L - 3.1 - 0.55, 7.6 + 2.3 - 0.55, L - 3.1 + 0.55, 7.6 + 2.3 + 0.55),
]


def box(c, s):
    return (c[0] - s[0] / 2, c[1] - s[1] / 2, c[0] + s[0] / 2, c[1] + s[1] / 2)


def overlap(a, b):
    return a[0] < b[2] - 1e-6 and b[0] < a[2] - 1e-6 and a[1] < b[3] - 1e-6 and b[1] < a[3] - 1e-6


errors = []
for name, parts, extra in (("top", top, []), ("bottom", bot, holes_bot)):
    items = [(k, box(*v)) for k, v in parts.items()] + [(f"hole{i}", h) for i, h in enumerate(extra)]
    for i, (a, ba) in enumerate(items):
        if not a.startswith("J1") and not a.startswith("hole"):
            if ba[0] < 0 or ba[1] < 0 or ba[3] > W or (ba[2] > L):
                errors.append(f"{name}: {a} outside the board {tuple(round(v, 2) for v in ba)}")
        for b, bb in items[i + 1:]:
            if overlap(ba, bb):
                errors.append(f"{name}: {a} / {b}")
area_top = sum(v[1][0] * v[1][1] for k, v in top.items() if not k.startswith("J1"))
area_bot = sum(v[1][0] * v[1][1] for v in bot.values())
print(f"board {L} x {W} mm = {L * W:.0f} mm2; courtyard area top {area_top:.0f}, bottom {area_bot:.0f} mm2")
print(f"top parts {len(top) - 1}, bottom parts {len(bot)}")
for e in errors:
    print("OVERLAP", e)
print(len(errors), "problems")
