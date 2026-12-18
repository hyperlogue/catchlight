"""Package Ming-Image-0.2-Design-Layer output as the layer directory
`catchlight-editor rig` reads.

    python ming_layers.py --drawing portrait.png --prompt prompt.txt \
        --layers outputs/layers --out portrait-layers

Ming writes `layer_01.png`, `layer_02.png`, ... front to back, one per
`Layer N: <name>. <description>` line of the prompt. Each unique name identifies a piece. The Background layer
is dropped. Layers are scaled to the drawing, cropped to their alpha and
listed in paint order in layers.json beside drawing.png.

Needs Pillow, which the Ming environment has.
"""

import argparse
import json
import re
from pathlib import Path

from PIL import Image

LINE = re.compile(r"^\s*Layer\s+(\d+)\s*:\s*([^.]+)\.", re.IGNORECASE)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--drawing", type=Path, required=True)
    parser.add_argument("--prompt", type=Path, required=True)
    parser.add_argument("--layers", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()

    names = {}
    for line in args.prompt.read_text().splitlines():
        if match := LINE.match(line):
            names[int(match[1])] = match[2].strip()
    if not names:
        raise SystemExit(f"{args.prompt}: no 'Layer N: <name>.' lines")

    drawing = Image.open(args.drawing).convert("RGBA")
    width, height = drawing.size
    args.out.mkdir(parents=True, exist_ok=True)
    drawing.save(args.out / "drawing.png")

    parts = {}
    for index, name in sorted(names.items(), reverse=True):
        if name.lower() == "background":
            continue
        part = name.lower()
        if part in parts:
            raise SystemExit(f"layer {index} repeats {part!r}")
        source = args.layers / f"layer_{index:02d}.png"
        layer = Image.open(source).convert("RGBA")
        if layer.size != (width, height):
            layer = layer.resize((width, height), Image.LANCZOS)
        box = layer.getchannel("A").getbbox()
        if box is None:
            print(f"skipping empty layer {index} {part!r}")
            continue
        file = f"part-{index:02d}.png"
        layer.crop(box).save(args.out / file)
        left, top, right, bottom = box
        parts[part] = {"name": part, "file": file,
                       "place": [left, top, right - left, bottom - top]}
        if part in ("eye-aperture-l", "eye-aperture-r"):
            parts[part]["opacity"] = 0

    manifest = {"world": [width, height], "drawing": "drawing.png", "layers": list(parts.values())}
    (args.out / "layers.json").write_text(json.dumps(manifest, indent=2))
    print(f"wrote {len(parts)} layers to {args.out}")


if __name__ == "__main__":
    main()
