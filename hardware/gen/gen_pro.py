#!/usr/bin/env python3
"""Write hardware/panicor.kicad_pro: design rules (JLCPCB, research.md 6) and net
classes. Run before gen_pcb.py."""
import json
import os

HW = os.path.normpath(os.path.join(os.path.dirname(__file__), ".."))

POWER_NETS = ["VBUS", "+3V3", "GND"]

PRO = {
    "meta": {"filename": "panicor.kicad_pro", "version": 3},
    "board": {
        "design_settings": {
            "defaults": {
                "board_outline_line_width": 0.1,
                "copper_line_width": 0.2,
                "silk_line_width": 0.12,
                "silk_text_size_h": 0.8,
                "silk_text_size_v": 0.8,
                "silk_text_thickness": 0.12,
            },
            "rules": {
                # JLCPCB 1-2 layer, 1 oz: 0.10/0.10 mm minimum; we stay above it.
                "min_clearance": 0.127,
                "min_track_width": 0.1,  # JLCPCB minimum (1-2 layer 0.10, 4 layer 0.09; research.md 6); Freerouting necks down at QFN pads
                "min_via_diameter": 0.5,
                "min_via_annular_width": 0.13,
                "min_through_hole_diameter": 0.2,  # module EPAD vias
                "min_hole_to_hole": 0.25,
                "min_hole_clearance": 0.25,
                "min_copper_edge_clearance": 0.3,
                "min_silk_clearance": 0.0,
                "solder_mask_to_copper_clearance": 0.0,
                "min_text_height": 0.6,
                "min_text_thickness": 0.1,
            },
            "rule_severities": {
                "lib_footprint_issues": "ignore",
                "lib_footprint_mismatch": "ignore",
                "silk_overlap": "ignore",
                "silk_over_copper": "warning",
                "silk_edge_clearance": "ignore",
            },
            "track_widths": [0.0, 0.15, 0.2, 0.3, 0.4],
            "via_dimensions": [{"diameter": 0.0, "drill": 0.0}, {"diameter": 0.6, "drill": 0.3}],
        },
    },
    "net_settings": {
        "classes": [
            {"name": "Default", "clearance": 0.127, "track_width": 0.15, "via_diameter": 0.6, "via_drill": 0.3,
             "microvia_diameter": 0.3, "microvia_drill": 0.1, "diff_pair_width": 0.2, "diff_pair_gap": 0.25,
             "wire_width": 6, "bus_width": 12, "line_style": 0, "schematic_color": "rgba(0, 0, 0, 0.000)",
             "pcb_color": "rgba(0, 0, 0, 0.000)", "priority": 2147483647},
            {"name": "Power", "clearance": 0.127, "track_width": 0.4, "via_diameter": 0.6, "via_drill": 0.3,
             "microvia_diameter": 0.3, "microvia_drill": 0.1, "diff_pair_width": 0.2, "diff_pair_gap": 0.25,
             "wire_width": 6, "bus_width": 12, "line_style": 0, "schematic_color": "rgba(0, 0, 0, 0.000)",
             "pcb_color": "rgba(0, 0, 0, 0.000)", "priority": 0},
        ],
        "meta": {"version": 4},
        "netclass_assignments": None,
        "netclass_patterns": [{"netclass": "Power", "pattern": n} for n in POWER_NETS],
    },
    "libraries": {"pinned_footprint_libs": [], "pinned_symbol_libs": []},
    "pcbnew": {"page_layout_descr_file": ""},
    "schematic": {"meta": {"version": 1}},
    "sheets": [],
    "text_variables": {},
}

def write():
    with open(os.path.join(HW, "panicor.kicad_pro"), "w") as f:
        json.dump(PRO, f, indent=2)
        f.write("\n")


if __name__ == "__main__":
    write()
    print("wrote panicor.kicad_pro")
