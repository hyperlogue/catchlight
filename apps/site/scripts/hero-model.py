#!/usr/bin/env python3
"""Builds `assets/characters/lan-hero.clm`, the Lan the homepage's hero plays, from `lan.clm`.

The hero never shows her below the waist, so this Lan has no legs, feet or skirt, her top and arms
end a little under the lowest frame the hero takes, and every drawn texture holds the same number
of texels per world unit: the head's are scaled down to it, and the top, arms and neck, which
`lan.clm` keeps at half the drawing's resolution, are drawn again from the drawing's layers.

Run it from the repository root after `cargo build --release -p catchlight-cli` and
`cargo build -p catchlight-editor-server`, and again whenever `lan.clm` changes:

    uv run --with pillow apps/site/scripts/hero-model.py

It prints each texture's texels per world unit before and after. The hero's poster,
`assets/home-poster.webp`, is a picture of this model and is drawn again after it.
"""

import hashlib
import io
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageChops, ImageFilter

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'python'))
import catchlight as cl  # noqa: E402

CLI = ROOT / 'target/release/catchlight-cli'
LAN = ROOT / 'assets/characters/lan.clm'
LAYERS = ROOT / 'assets/characters/lan/optimized'
OUT = ROOT / 'assets/characters/lan-hero.clm'

# Texels per world unit, which is the drawing's own resolution: one world unit is two of its pixels.
DENSITY = 2.0
# Where the drawing's top-left corner is in the world, y up.
LEFT, TOP = -257.84, 998.17
# World y under which the body is cut. The hero's lowest frame ends at 370, and no pose of the
# body lifts a vertex from under this line that far.
CUT = 335.0
GONE = ('legwear', 'footwear', 'bottomwear')
# The body's parts that are drawn from a layer of the drawing. Each one's mesh spans its texture.
DRAWN = {'topwear': 'topwear', 'handwear-l': 'handwear', 'handwear-r': 'handwear', 'neck': 'neck'}


def rest(nodes):
    """Each node's vertices in the world at rest."""
    with tempfile.TemporaryDirectory() as work:
        spec = Path(work) / 'spec.json'
        spec.write_text(json.dumps({'schema': 1, 'requests': {
            'rest': {'rect': [LEFT, TOP - 1940, 512, 1940], 'scale': 0.05, 'geometry': nodes},
        }}))
        subprocess.run([CLI, 'render', LAN, '--spec', spec, '--out-dir', Path(work) / 'out'],
                       check=True, stdout=subprocess.DEVNULL)
        found = json.loads((Path(work) / 'out/rest--geometry.json').read_text())['nodes']
    return {node: [(x, y) for x, y, *_ in found[node]['world']] for node in nodes}


def cropped(mesh, world, low):
    """The triangles of `mesh` that reach `low` or above, and the vertices they keep, old index by new."""
    triangles = [t for t in mesh.indices if any(world[v][1] >= low for v in t)]
    kept = sorted({v for t in triangles for v in t})
    new = {old: index for index, old in enumerate(kept)}
    return kept, [tuple(new[v] for v in t) for t in triangles]


def encoded(image):
    out = io.BytesIO()
    image.save(out, 'PNG', optimize=True)
    return out.getvalue()


def redrawn(layer, box, texture, corner):
    """`box` of `texture`, at the density, drawn from the drawing's `layer`.

    The rig recoloured what it took from the layer, so what the texture has that the layer at its
    size has not is added back, smoothed: it is a change of colour, not of line.
    """
    left, top, right, bottom = box
    wide, tall = right - left, bottom - top
    scale = DENSITY
    part = json.loads((LAYERS / 'info.json').read_text())['parts'][layer.replace('-', ' ')]['xyxy']
    drawing = Image.new('RGBa', (1024, 3880))
    drawing.paste(Image.open(LAYERS / f'{layer}.png').convert('RGBa'), tuple(part[:2]))
    # The texture's corner is not on a pixel of the drawing.
    at = (corner[0] + left * 2, corner[1] + top * 2)
    fine = drawing.transform((round(wide * scale), round(tall * scale)), Image.Transform.AFFINE,
                             (2 / scale, 0, at[0], 0, 2 / scale, at[1]), Image.Resampling.BICUBIC)
    have = texture.convert('RGBa').crop(box)
    coarse = fine.resize(have.size, Image.Resampling.BOX)
    for more, less in ((have, coarse), (coarse, have)):
        change = ImageChops.subtract(more, less).filter(ImageFilter.GaussianBlur(1))
        change = change.resize(fine.size, Image.Resampling.BICUBIC)
        fine = (ImageChops.add if more is have else ImageChops.subtract)(fine, change)
    return fine.convert('RGBA')


def main():
    with cl.launch(root='/') as server, tempfile.TemporaryDirectory() as work:
        client = server.client()
        session = client.open(LAN)
        send = client.send

        nodes = {}

        def walk(node, parent):
            nodes[node.id] = {'kind': node.kind, 'parent': parent, 'children': [c.id for c in node.children]}
            for child in node.children:
                walk(child, node.id)
        walk(send(cl.NodeTree(session=session)).root, None)

        send(cl.ExportManifest(session=session, path=str(Path(work) / 'lan.json')))
        files = {hashlib.sha256(path.read_bytes()).hexdigest(): path for path in Path(work).glob('*.png')}
        textures = {t.id: t for t in send(cl.TextureList(session=session)).textures}

        for node in [n for n in nodes if n.startswith(GONE) and nodes[n]['kind'] == cl.NodeKind.PART]:
            send(cl.NodeDelete(session=session, node=node))
            nodes[nodes.pop(node)['parent']]['children'].remove(node)

        meshed = [n for n, v in nodes.items() if v['kind'] in (cl.NodeKind.PART, cl.NodeKind.MESH_GROUP)]
        world = rest(meshed)
        meshes = {n: send(cl.MeshGet(session=session, node=n)).mesh for n in meshed}
        parts = {n: send(cl.CommandNodeInfo(session=session, node=n)).node
                 for n in meshed if nodes[n]['kind'] == cl.NodeKind.PART}
        shared = {}
        for node, info in parts.items():
            shared.setdefault(info.texture, []).append(node)

        report, cut = [], set()
        for node, info in parts.items():
            if info.texture is None:
                continue
            mesh, texture = meshes[node], textures[info.texture]
            size = (texture.width, texture.height)
            image = Image.open(files[texture.sha256]).convert('RGBA')

            # Catchlight maps a texture onto its mesh along the axes, so the mesh's extent in the
            # texture against its extent in the part gives the texels a unit holds.
            spans = [max(axis) - min(axis) for axis in (*zip(*mesh.verts), *zip(*mesh.uvs))]
            density = size[0] * spans[2] / spans[0]

            kept = None
            box = (0, 0, *size)
            if min(y for _, y in world[node]) < CUT and max(y for _, y in world[node]) > CUT:
                kept, triangles = cropped(mesh, world[node], CUT)
                texels = [(mesh.uvs[v][0] * size[0], mesh.uvs[v][1] * size[1]) for v in kept]
                box = (max(0, int(min(x for x, _ in texels)) - 1), max(0, int(min(y for _, y in texels)) - 1),
                       min(size[0], int(max(x for x, _ in texels)) + 2), min(size[1], int(max(y for _, y in texels)) + 2))

            if node in DRAWN:
                corner = ((min(x for x, _ in world[node]) - LEFT) * 2, (TOP - max(y for _, y in world[node])) * 2)
                image, now = redrawn(DRAWN[node], box, image, corner), DENSITY
            else:
                # What is below the density and has no layer is a shadow or a shade: soft, and kept.
                image, now = image.crop(box), density
                if density > DENSITY:
                    # A filter that overshoots leaves white specks where the blush's alpha steps.
                    image = image.resize(tuple(max(1, round(side * DENSITY / density)) for side in image.size),
                                         Image.Resampling.HAMMING)
                    now = DENSITY
            if kept is None and now == density:
                report.append((node, density, now, size, size))
                continue
            if kept is None and len(shared[info.texture]) > 1:
                raise SystemExit(f'{node} shares {info.texture}, which would be scaled for one part only')

            if kept is not None:
                wide, tall = box[2] - box[0], box[3] - box[1]
                slots = send(cl.Slots(session=session, node=node)).slots
                send(cl.MeshSet(
                    session=session, node=node,
                    verts=[mesh.verts[v] for v in kept],
                    uvs=[((mesh.uvs[v][0] * size[0] - box[0]) / wide, (mesh.uvs[v][1] * size[1] - box[1]) / tall)
                         for v in kept],
                    indices=triangles, origin=mesh.origin,
                    deform_mapping=[[cl.VertexWeight(vertex=v, weight=1.0)] for v in kept],
                ))
                # A new mesh empties the part's slots.
                for slot in slots:
                    if slot.vertex in kept:
                        send(cl.SlotFill(session=session, node=node, slot=slot.id, vertex=kept.index(slot.vertex)))
                    elif slot.vertex is not None:
                        print(f'{node}: slot {slot.id} was on a vertex that is cut away')
                cut.add(node)
            path = Path(work) / f'{node}.png'
            path.write_bytes(encoded(image))
            client.add_texture(session, node, path)
            report.append((node, density, now, size, image.size))

        # A mesh group over a cut part is cut where the lowest thing it still deforms ends, from
        # the leaves up. That counts a group under it whole: its vertices are deformed too.
        def lowest(node):
            below = [low for low in map(lowest, nodes[node]['children']) if low is not None]
            if node not in world:
                return min(below, default=None)
            mesh, points = meshes[node], world[node]
            kept = range(len(points))
            if node in cut:
                kept = cropped(mesh, points, CUT)[0]
            elif nodes[node]['kind'] == cl.NodeKind.MESH_GROUP and below and any(part in cut for part in under(node)):
                kept, triangles = cropped(mesh, points, min(below))
                if len(kept) < len(points):
                    send(cl.MeshSet(
                        session=session, node=node,
                        verts=[mesh.verts[v] for v in kept], uvs=[mesh.uvs[v] for v in kept],
                        indices=triangles, origin=mesh.origin,
                        deform_mapping=[[cl.VertexWeight(vertex=v, weight=1.0)] for v in kept],
                    ))
                    print(f'{node}: {len(points)} vertices cut to {len(kept)}')
            return min([*below, *(points[v][1] for v in kept)])

        def under(node):
            for child in nodes[node]['children']:
                yield child
                yield from under(child)
        lowest(next(n for n, v in nodes.items() if v['parent'] is None))

        for warning in client.extension_warnings(session):
            print('warning:', warning)
        client.save_to(session, OUT)

    for node, before, after, was, now in sorted(report, key=lambda row: (-row[2], row[0])):
        print(f'{node:26s} {before:6.2f} -> {after:5.2f} texels per unit   {was[0]}x{was[1]} -> {now[0]}x{now[1]}')
    print(f'{OUT.relative_to(ROOT)}: {OUT.stat().st_size} bytes, from {LAN.stat().st_size}')


if __name__ == '__main__':
    main()
