#!/usr/bin/env python3
"""Compare a KiCad netlist (kicad-cli sch export netlist) with design.py. Exit 1 on mismatch."""
import re
import sys

import design


def parse(path):
    s = open(path).read()
    s = s[s.index("(nets"):]
    got = {}
    for block in re.split(r"\(net\s*\(code", s)[1:]:
        name = re.search(r'\(name "([^"]*)"\)', block).group(1)
        for ref, pin in re.findall(r'\(node\s*\(ref "([^"]+)"\)\s*\(pin "([^"]+)"\)', block):
            got[(ref, pin)] = name
    return got


got = parse(sys.argv[1])
want = {(p["ref"], k): v for p in design.PARTS if p["board"] for k, v in p["pins"].items() if v}
bad = [(k, want[k], got.get(k)) for k in sorted(want) if got.get(k) != want[k]]
extra = [(k, v) for k, v in sorted(got.items()) if k not in want and not v.startswith("unconnected")]
print(f"netlist: {len(want)} connected pins checked, {len(bad)} mismatches, {len(extra)} unexpected")
for b in bad + extra:
    print("  ", b)
sys.exit(1 if bad or extra else 0)
