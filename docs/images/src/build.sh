#!/usr/bin/env bash
# The pictures of README.md: each NAME.html here becomes docs/images/NAME.png at twice its size.
# Needs chromium and, for the font (Barlow, OFL), the network. The board pictures in this folder
# come from hardware/gen/render.py.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d "$PWD/.build.XXXXXX")
trap 'rm -rf "$work"' EXIT
cp ./*.png "$work/"
for f in *.html; do
    size=$(sed -n '1s/.*width: \([0-9]*\)px; height: \([0-9]*\)px.*/\1,\2/p' "$f")
    { echo '<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Barlow:wght@400;500;600&family=Barlow+Semi+Condensed:wght@700&display=block"><style>body{margin:0}</style>'; cat "$f"; } >"$work/$f"
    chromium --headless --disable-gpu --hide-scrollbars --allow-file-access-from-files --force-device-scale-factor=2 \
        --virtual-time-budget=10000 --window-size="$size" --screenshot="$PWD/../${f%.html}.png" "file://$work/$f" 2>/dev/null
done
