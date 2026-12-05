"""Package Ming-Image-0.2-Design-Layer output as the layer directory
`catchlight-editor rig` reads.

    python ming_layers.py --drawing portrait.png --prompt prompt.txt \
        --layers outputs/layers --out portrait-layers

Ming writes `layer_01.png`, `layer_02.png`, ... front to back, one per
`Layer N: <name>. <description>` line of the prompt. A name the rig knows
(`crates/catchlight-auto-rig/src/tags.rs`) gets the handling the rig has for
it; any other name is kept as its own part. The Background layer is dropped.
Layers are scaled to the drawing's size, cropped to their alpha, and written
to `<out>/optimized/` with an `info.json`; the drawing goes beside it as `src_img.png`.

Needs Pillow, which the Ming environment has.
"""

import argparse
import json
import re
from pathlib import Path

from PIL import Image

TAGS = {
    "back hair", "front hair", "side hair", "hair", "head", "face", "neck",
    "neckwear", "topwear", "handwear", "bottomwear", "legwear", "footwear",
    "tail", "wings", "objects", "headwear", "eyewear", "earwear", "nose",
    "mouth", "eyewhite", "irides", "eyelash", "eyebrow", "ears",
}
SIDED = ("eyewhite", "irides", "eyelash", "eyebrow", "ears", "handwear",
         "legwear", "footwear")
LINE = re.compile(r"^\s*Layer\s+(\d+)\s*:\s*([^.]+)\.", re.IGNORECASE)


def tag(name):
    name = name.strip().lower()
    if name in TAGS or any(name in (f"{s}-l", f"{s}-r") for s in SIDED):
        return name
    return None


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
    optimized = args.out / "optimized"
    optimized.mkdir(parents=True, exist_ok=True)
    drawing.save(args.out / "src_img.png")

    parts = {}
    count = max(names)
    for index, name in sorted(names.items()):
        if name.lower() == "background":
            continue
        part = tag(name)
        if part is None:
            part = name.strip().lower()
            print(f"layer {index} {part!r} is not a See-through tag; kept as its own part")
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
        layer.crop(box).save(optimized / f"{part}.png")
        # Larger depth is farther; layer 1 is frontmost.
        parts[part] = {"xyxy": list(box), "depth_median": index / count}

    info = {"parts": parts, "frame_size": [height, width]}
    (optimized / "info.json").write_text(json.dumps(info, indent=2))
    print(f"wrote {len(parts)} layers to {optimized}")


if __name__ == "__main__":
    main()
