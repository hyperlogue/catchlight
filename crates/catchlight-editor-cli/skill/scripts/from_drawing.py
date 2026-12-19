"""Repaint the texels of character-job layers that show at rest with the
drawing's own pixels, keeping every texel hidden at rest as it is.

    python from_drawing.py --drawing drawing.png --composite all.png \
        --out fixed eyelash-l.png irides-l.png

Every PNG is on the job's canvas, as `catchlight-editor-cli character-job
copy` writes it: `copy drawing`, `copy layers/` for the composite, and
`copy layers/<tag>` for each layer. A texel shows at rest where the layer
is nearly opaque and the composite has its colour. `--erode` keeps that
many pixels away from the edge of what shows, so a neighbour's rim (an
iris on the eye white, say) is not painted into the layer.

Needs Pillow and NumPy.
"""

import argparse
from pathlib import Path

import numpy as np
from PIL import Image


def rgba(path):
    return np.asarray(Image.open(path).convert("RGBA")).astype(np.int16)


def erode(mask, steps):
    for _ in range(steps):
        inner = mask.copy()
        inner[1:, :] &= mask[:-1, :]
        inner[:-1, :] &= mask[1:, :]
        inner[:, 1:] &= mask[:, :-1]
        inner[:, :-1] &= mask[:, 1:]
        mask = inner
    return mask


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--drawing", type=Path, required=True)
    parser.add_argument("--composite", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--tolerance", type=int, default=24, help="0..255 per channel")
    parser.add_argument("--min-alpha", type=int, default=230, help="0..255")
    parser.add_argument("--erode", type=int, default=1, help="pixels")
    parser.add_argument("layers", type=Path, nargs="+")
    args = parser.parse_args()

    drawing = rgba(args.drawing)
    composite = rgba(args.composite)
    if drawing.shape != composite.shape:
        raise SystemExit(f"{args.drawing} and {args.composite} differ in size")
    args.out.mkdir(parents=True, exist_ok=True)
    for path in args.layers:
        layer = rgba(path)
        if layer.shape != drawing.shape:
            raise SystemExit(f"{path} is not on the drawing's canvas")
        same = np.abs(composite[..., :3] - layer[..., :3]).max(-1) <= args.tolerance
        shows = erode((layer[..., 3] >= args.min_alpha) & same, args.erode)
        before = np.abs(drawing[..., :3] - layer[..., :3]).max(-1)[shows]
        out = layer.copy()
        out[shows, :3] = drawing[shows, :3]
        Image.fromarray(out.astype(np.uint8), "RGBA").save(args.out / path.name)
        changed = int((before > args.tolerance).sum())
        print(f"{path.name}: {shows.sum()} texels show at rest, {changed} differed from the drawing")


if __name__ == "__main__":
    main()
