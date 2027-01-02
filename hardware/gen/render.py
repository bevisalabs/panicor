#!/usr/bin/env python3
"""The pictures of the board in README.md: docs/images/banner.png and docs/images/pcb.png.

    hardware/gen/render.py MODELS

MODELS is a folder with KiCad's 3D models (the package kicad-library-3d, or only the files
panicor.kicad_pcb names, from gitlab.com/kicad/libraries/kicad-packages3D) and Espressif's
ESP32-C5-MINI-1.STEP (github.com/espressif/kicad-libraries, 3dmodels/espressif.3dshapes).
Needs kicad-cli and rsvg-convert. The design file is not changed: a temporary copy gets the
module's 3D model, which KiCad's own library does not have.
"""
import base64
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
BOARD = ROOT / "hardware/panicor.kicad_pcb"
OUT = ROOT / "docs/images"
MODULE = '(footprint "panicor:ESP32-C5-MINI-1"'
# The model's origin is its corner, the footprint's its centre (15.4 mm wide), mm.
MODULE_OFFSET = (-7.7, -7.7)
FONT = "font-family='Cantarell, Inter, Noto Sans, DejaVu Sans, sans-serif'"
BACKGROUND = """<defs><radialGradient id='bg' cx='70%' cy='40%' r='95%'>
<stop offset='0' stop-color='#26364a'/><stop offset='1' stop-color='#0d131b'/></radialGradient></defs>
<rect width='100%' height='100%' rx='24' fill='url(#bg)'/>"""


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


def render(board: pathlib.Path, models: pathlib.Path, name: str, *view: str) -> str:
    """One transparent picture, as a data URI."""
    png = board.with_name(f"{name}.png")
    # An own settings folder: "user" quality without the user's settings (shadows, no floor).
    env = os.environ | {"KICAD_CONFIG_HOME": str(board.parent / "config"), "KICAD10_3DMODEL_DIR": str(models)}
    subprocess.run(
        ["kicad-cli", "pcb", "render", "--quality", "user", "--background", "transparent", *view, "-o", png, board],
        check=True, env=env, stdout=subprocess.DEVNULL)
    return "data:image/png;base64," + base64.b64encode(png.read_bytes()).decode()


def write(name: str, width: int, height: int, body: str) -> None:
    svg = (f"<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' "
           f"width='{width}' height='{height}' viewBox='0 0 {width} {height}'>{BACKGROUND}{body}</svg>")
    OUT.mkdir(exist_ok=True)
    subprocess.run(["rsvg-convert", "--unlimited", "-o", OUT / name], input=svg.encode(), check=True)


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    models = pathlib.Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        board = board_with_module(models, pathlib.Path(tmp))
        size = ("-w", "1600", "-h", "1000")
        angled = render(board, models, "angled", "--side", "top", "--perspective", "--rotate", "-40,0,28",
                        "--zoom", "0.72", "--pan", "-1.2,0,0", *size)
        top = render(board, models, "top", "--side", "top", "--zoom", "0.84", "--pan", "-0.83,0,0", *size)
        bottom = render(board, models, "bottom", "--side", "bottom", "--zoom", "0.84", "--pan", "0.83,0,0", *size)

    write("banner.png", 1600, 560, f"""
<image x='640' y='-30' width='990' height='619' xlink:href='{angled}'/>
<g {FONT}><text x='90' y='250' font-size='112' font-weight='800' fill='#ffffff'>panicor</text>
<text x='94' y='322' font-size='38' fill='#c9d6e4'>Move it, and it switches off.</text>
<text x='94' y='392' font-size='27' fill='#8fa3b8'>A USB dongle that cuts the power of your</text>
<text x='94' y='428' font-size='27' fill='#8fa3b8'>Linux machine when someone takes it.</text></g>""")

    write("pcb.png", 1600, 500, f"""
<image x='0' y='-45' width='780' height='488' xlink:href='{top}'/>
<image x='820' y='-45' width='780' height='488' xlink:href='{bottom}'/>
<g {FONT} text-anchor='middle'>
<text x='390' y='405' font-size='32' font-weight='700' fill='#ffffff'>Top</text>
<text x='390' y='445' font-size='24' fill='#8fa3b8'>processor module and USB plug</text>
<text x='1210' y='405' font-size='32' font-weight='700' fill='#ffffff'>Bottom</text>
<text x='1210' y='445' font-size='24' fill='#8fa3b8'>motion sensor and power supply</text></g>""")


if __name__ == "__main__":
    main()
