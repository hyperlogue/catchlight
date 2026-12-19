# /// script
# requires-python = ">=3.9"
# dependencies = ["numpy", "pillow"]
# ///
"""Cut the rest pose and the character job's drawing into tiles at the
drawing's size, drawing, model and difference side by side, most different
first.

    uv run rest_tiles.py --out tiles [--version N]

It runs `catchlight-editor-cli` (`--cli` names another command, such as
`npx --yes @catchlight/editor-cli@latest`) to copy the drawing and draw the
rest pose on its canvas, and keeps both in `--out`. A pixel differs as
`check rest` counts it: on white, a channel off by more than 32 of 255, with
no drawing pixel within one pixel that close. The difference panel greys the
drawing and paints those pixels red.
"""

import argparse
import shlex
import subprocess
from pathlib import Path

import numpy as np
from PIL import Image

OFF = 32
CANVAS = 8


def on_white(path):
    rgba = np.asarray(Image.open(path).convert("RGBA")).astype(np.int32)
    a = rgba[..., 3:]
    return ((rgba[..., :3] * a + 255 * (255 - a) + 127) // 255).astype(np.int16), rgba[..., 3]


def starts(lo, hi, t):
    """Tiles of `t` spread evenly over lo..hi, overlapping rather than
    running past it."""
    n = max(1, -(-(hi - lo) // t))
    return sorted({int(round(v)) for v in np.linspace(lo, max(lo, hi - t), n)})


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--version", help="a saved version; the live model without it")
    parser.add_argument("--tile", type=int, default=384, help="drawing pixels a side")
    parser.add_argument("--cli", default="catchlight-editor-cli")
    args = parser.parse_args()

    args.out.mkdir(parents=True, exist_ok=True)
    cli = shlex.split(args.cli)
    drawing_png, rest_png = args.out / "drawing.png", args.out / "rest.png"
    subprocess.run([*cli, "character-job", "copy", "drawing", "--out", str(drawing_png)], check=True)
    w, h = Image.open(drawing_png).size
    # The drawing's pixels are world units, centred on the origin, as `check rest` lays it.
    render = [*cli, "preview", "--camera", f"0,0,{h}", "--size", f"{w}x{h}"]
    render += ["--background", "transparent", "--out", str(rest_png)]
    subprocess.run(render + (["--version", args.version] if args.version else []), check=True)

    drawing, drawing_alpha = on_white(drawing_png)
    model, model_alpha = on_white(rest_png)
    painted = (drawing_alpha > 0) & ((255 - drawing).max(-1) > CANVAS)
    character = painted | (model_alpha > 0)
    padded = np.pad(drawing, ((1, 1), (1, 1), (0, 0)), mode="edge")
    differs = character.copy()
    for dy in range(3):
        for dx in range(3):
            differs &= np.abs(model - padded[dy:dy + h, dx:dx + w]).max(-1) > OFF
    if not character.any():
        raise SystemExit("neither picture draws anything")
    ys, xs = np.nonzero(character)
    print(f"{differs.sum() * 100 / character.sum():.2f} % of the character differs")

    grey = (drawing.mean(-1, keepdims=True) * 0.35 + 255 * 0.65).astype(np.int16).repeat(3, -1)
    grey[differs] = (220, 0, 0)
    tiles = []
    for top in starts(ys.min(), ys.max() + 1, args.tile):
        for left in starts(xs.min(), xs.max() + 1, args.tile):
            box = (slice(top, min(top + args.tile, h)), slice(left, min(left + args.tile, w)))
            if character[box].any():
                tiles.append((int(differs[box].sum()), top, left, box))
    tiles.sort(key=lambda tile: -tile[0])

    for n, (count, top, left, box) in enumerate(tiles, 1):
        gap = np.full((box[0].stop - top, 8, 3), 255, np.int16)
        row = np.concatenate([drawing[box], gap, model[box], gap, grey[box]], 1)
        name = args.out / f"{n:02}.png"
        Image.fromarray(row.astype(np.uint8), "RGB").save(name)
        bottom, right = box[0].stop, box[1].stop
        world = f"x {left - w / 2:g}..{right - w / 2:g}  y {h / 2 - bottom:g}..{h / 2 - top:g}"
        print(f"{name}  {count} px differ  {world}")


if __name__ == "__main__":
    main()
