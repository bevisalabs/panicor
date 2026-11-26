#!/usr/bin/env bash
# Checks and fabrication outputs for JLCPCB (research.md 6.1).
#
#   hardware/gen/fab.sh            ERC, DRC + schematic parity, then outputs into hardware/fab/
#   hardware/gen/fab.sh --preview  also when the board is not fully routed (no Gerber zip)
#
# Outputs: Gerbers + drill (zip for upload), BOM (CSV), pick-and-place (CSV), schematic PDF,
# assembly drawings (PDF, top and bottom).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
hw="$(cd "$here/.." && pwd)"
out="$hw/fab"
preview=0
[ "${1:-}" = "--preview" ] && preview=1

cd "$hw"
rm -rf "$out"
mkdir -p "$out/gerber"
quiet() { "$@" 2>&1 | grep -v -E 'Debug:|^$' || true; }

echo "== ERC"
kicad-cli sch erc --severity-all --exit-code-violations -o "$out/erc.rpt" "$hw/panicor.kicad_sch" >/dev/null \
    || { echo "ERC failed, see $out/erc.rpt"; exit 1; }
kicad-cli sch export netlist -o "$out/panicor.net" "$hw/panicor.kicad_sch" >/dev/null
(cd "$here" && python3 check_netlist.py "$out/panicor.net")

echo "== DRC (with schematic parity)"
drc_rc=0
kicad-cli pcb drc --schematic-parity --severity-error --exit-code-violations -o "$out/drc.rpt" \
    "$hw/panicor.kicad_pcb" >/dev/null 2>&1 || drc_rc=$?
grep -E '^\*\* Found' "$out/drc.rpt" || true
if [ "$drc_rc" != 0 ]; then
    if [ "$preview" = 1 ]; then
        echo "DRC not clean (preview mode, continuing): see $out/drc.rpt"
    else
        echo "DRC failed, see $out/drc.rpt (unrouted board? run gen/route.sh or route in KiCad)"
        exit 1
    fi
fi

echo "== outputs"
copper="F.Cu,B.Cu"; ncu=2
# 4-layer board when the layer table lists In1.Cu as a copper layer
grep -q -E '"In1\.Cu" (signal|power|mixed|jumper)' "$hw/panicor.kicad_pcb" && { copper="F.Cu,In1.Cu,In2.Cu,B.Cu"; ncu=4; }
layers="$copper,F.Paste,B.Paste,F.Silkscreen,B.Silkscreen,F.Mask,B.Mask,Edge.Cuts"
quiet kicad-cli pcb export gerbers --layers "$layers" --use-drill-file-origin --subtract-soldermask \
    -o "$out/gerber/" "$hw/panicor.kicad_pcb"
quiet kicad-cli pcb export drill --format excellon --excellon-units mm --excellon-separate-th \
    --excellon-oval-format alternate --generate-map --map-format gerberx2 -o "$out/gerber/" "$hw/panicor.kicad_pcb"
quiet kicad-cli pcb export pos --format csv --units mm --side both --exclude-dnp \
    -o "$out/panicor-cpl.csv" "$hw/panicor.kicad_pcb"
quiet kicad-cli sch export bom --fields 'Reference,Value,Footprint,LCSC,MPN,${QUANTITY}' \
    --labels 'Designator,Value,Footprint,LCSC,MPN,Qty' --group-by 'Value,Footprint,LCSC,MPN' \
    --exclude-dnp -o "$out/panicor-bom.csv" "$hw/panicor.kicad_sch"
quiet kicad-cli sch export pdf -o "$out/panicor-schematic.pdf" "$hw/panicor.kicad_sch"
quiet kicad-cli pcb export pdf --layers "F.Fab,F.Courtyard,Edge.Cuts" --mode-single --include-border-title \
    -o "$out/panicor-assembly-top.pdf" "$hw/panicor.kicad_pcb"
quiet kicad-cli pcb export pdf --layers "B.Fab,B.Courtyard,Edge.Cuts" --mode-single --mirror --include-border-title \
    -o "$out/panicor-assembly-bottom.pdf" "$hw/panicor.kicad_pcb"
if [ "$drc_rc" = 0 ]; then
    python3 -c 'import os, sys, zipfile
src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
    for n in sorted(os.listdir(src)):
        z.write(os.path.join(src, n), n)' "$out/gerber" "$out/panicor-gerber-jlcpcb.zip"
    echo "upload: $out/panicor-gerber-jlcpcb.zip ($ncu layers, 1.6 mm, stencil with paste layers)"
else
    echo "preview only: no Gerber zip from an unrouted/failing board"
fi
ls -1 "$out"
