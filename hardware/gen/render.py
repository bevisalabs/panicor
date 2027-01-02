#!/usr/bin/env python3
"""The pictures of the board in docs/images/src, then the pictures of README.md made with them.

    hardware/gen/render.py MODELS

MODELS is a folder with KiCad's 3D models (the package kicad-library-3d, or only the files
panicor.kicad_pcb names, from gitlab.com/kicad/libraries/kicad-packages3D) and Espressif's
ESP32-C5-MINI-1.STEP (github.com/espressif/kicad-libraries, 3dmodels/espressif.3dshapes).
Needs kicad-cli, and chromium for docs/images/src/build.sh. The design file is not changed: a
temporary copy gets the module's 3D model, which KiCad's own library does not have.
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
BOARD = ROOT / "hardware/panicor.kicad_pcb"
OUT = ROOT / "docs/images/src"
MODULE = '(footprint "panicor:ESP32-C5-MINI-1"'
# The model's origin is its corner, the footprint's its centre (15.4 mm wide), mm.
MODULE_OFFSET = (-7.7, -7.7)


def board_with_module(models: pathlib.Path, work: pathlib.Path) -> pathlib.Path:
    step = models / "ESP32-C5-MINI-1.STEP"
    if not step.is_file():
        sys.exit(f"{step} is missing")
    text = BOARD.read_text()
    start = text.index(MODULE)
    depth = 0
    for end in range(start, len(text)):
        depth += (text[end] == "(") - (text[end] == ")")
        if depth == 0:
            break
    x, y = MODULE_OFFSET
    model = f'(model "{step}" (offset (xyz {x} {y} 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))\n'
    copy = work / BOARD.name
    copy.write_text(text[:end] + model + text[end:])
    shutil.copy(BOARD.with_suffix(".kicad_pro"), work)
    return copy


def render(board: pathlib.Path, models: pathlib.Path, name: str, *view: str) -> None:
    """One transparent picture."""
    png = OUT / f"{name}.png"
    # An own settings folder: "user" quality without the user's settings (shadows, no floor).
    env = os.environ | {"KICAD_CONFIG_HOME": str(board.parent / "config"), "KICAD10_3DMODEL_DIR": str(models)}
    subprocess.run(
        ["kicad-cli", "pcb", "render", "--quality", "user", "--background", "transparent", *view, "-o", png, board],
        check=True, env=env, stdout=subprocess.DEVNULL)


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    models = pathlib.Path(sys.argv[1]).resolve()
    flat = ("--zoom", "0.84", "-w", "1600", "-h", "700")
    with tempfile.TemporaryDirectory() as tmp:
        board = board_with_module(models, pathlib.Path(tmp))
        render(board, models, "angled", "--side", "top", "--perspective", "--rotate", "-38,0,24", "--zoom", "0.84",
               "--pan", "-0.9,0,0", "-w", "1600", "-h", "1000")
        render(board, models, "top", "--side", "top", "--pan", "-0.83,0,0", *flat)
        render(board, models, "bottom", "--side", "bottom", "--pan", "0.83,0,0", *flat)
    subprocess.run([OUT / "build.sh"], check=True)


if __name__ == "__main__":
    main()
