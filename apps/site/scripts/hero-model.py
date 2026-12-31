#!/usr/bin/env python3
"""Builds `assets/characters/lan-hero.clm`, the Lan the homepage's hero plays, from `lan.clm`, and
`assets/home-poster.webp`, the picture of her that stands in until she plays.

The hero never shows her below the waist, so this Lan has no legs, skirt, forearms or hands, her top
and arms end a little under the lowest frame the hero takes, and no texture holds more texels per
world unit than her hair's do: the head's are scaled down to that. Nothing is scaled up.

Run it from the repository root after `cargo build --release -p catchlight-cli` and
`cargo build -p catchlight-editor-server`, and again whenever `lan.clm` changes:

    uv run --with pillow apps/site/scripts/hero-model.py

It prints each texture's texels per world unit before and after.
"""

import hashlib
import io
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'python'))
import catchlight as cl  # noqa: E402

CLI = ROOT / 'target/release/catchlight-cli'
LAN = ROOT / 'assets/characters/lan.clm'
OUT = ROOT / 'assets/characters/lan-hero.clm'
POSTER = ROOT / 'assets/home-poster.webp'

# The part whose texels per world unit no texture is to exceed.
MEASURE = 'back-hair'
# Textures this close to the measure are left as they are.
NEAR = 1.02
# The world rectangle the whole of Lan is drawn in: left, bottom, width, height.
ALL = [-257.84, -941.83, 512, 1940]
# The middle and the height of the hero's first frame, `BUST` in hero-stage.tsx, and the poster's size.
MIDDLE, HEIGHT = (-2.8, 807.8), 484.0
SIZE = (924, 1050)
# World y where the hero's lowest frame ends, `PULLED` in hero-stage.tsx. A part that lies under it goes,
# and so do the pieces of an arm that reaches across her, which none does here.
LOWEST = 370.0
REACHING = '-reach'
# World y under which the body is cut. No pose of the body lifts a vertex from under it to LOWEST.
CUT = 335.0


def rest(nodes):
    """Each node's vertices in the world at rest."""
    with tempfile.TemporaryDirectory() as work:
        spec = Path(work) / 'spec.json'
        spec.write_text(json.dumps({'schema': 1, 'requests': {
            'rest': {'rect': ALL, 'scale': 0.05, 'geometry': nodes},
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


def density(mesh, texture):
    """The texels a unit of a part holds. Catchlight maps a texture onto its mesh along the axes, so
    it is the mesh's extent in the texture against its extent in the part."""
    xs, us = [x for x, _ in mesh.verts], [u for u, _ in mesh.uvs]
    return texture.width * (max(us) - min(us)) / (max(xs) - min(xs))


def poster():
    """The hero as she starts, in her happy mood and on nothing."""
    scale = SIZE[1] / HEIGHT
    corner = [middle - side / scale / 2 for middle, side in zip(MIDDLE, SIZE)]
    with tempfile.TemporaryDirectory() as work:
        spec = Path(work) / 'spec.json'
        spec.write_text(json.dumps({'schema': 1, 'requests': {'poster': {
            'rect': [*corner, SIZE[0] / scale, SIZE[1] / scale], 'scale': scale,
            'expressions': {'happy': 1}, 'background': {'srgb': [0, 0, 0], 'alpha': 0},
        }}}))
        subprocess.run([CLI, 'render', OUT, '--spec', spec, '--out-dir', work], check=True, stdout=subprocess.DEVNULL)
        picture = Image.open(Path(work) / 'poster.png').convert('RGBA')
        picture.crop((0, 0, *SIZE)).save(POSTER, quality=82, method=6)


def main():
    with cl.launch(root='/') as server, tempfile.TemporaryDirectory() as work:
        client = server.client()
        session = client.fork(client.open(LAN))
        send = client.send

        nodes = {}

        def walk(node, parent):
            nodes[node.id] = {'kind': node.kind, 'parent': parent, 'children': [c.id for c in node.children]}
            for child in node.children:
                walk(child, node.id)
        walk(send(cl.NodeTree(session=session)).root, None)

        send(cl.ExportManifest(session=session, path=str(Path(work) / 'lan.json')))
        files = {hashlib.sha256(path.read_bytes()).hexdigest(): path for path in Path(work).glob('tex*')}
        textures = {t.id: t for t in send(cl.TextureList(session=session)).textures}

        world = rest([n for n, v in nodes.items() if v['kind'] in (cl.NodeKind.PART, cl.NodeKind.MESH_GROUP)])
        for node in list(world):
            if nodes[node]['kind'] == cl.NodeKind.PART and (REACHING in node or max(y for _, y in world[node]) < LOWEST):
                send(cl.NodeDelete(session=session, node=node))
                nodes[nodes.pop(node)['parent']]['children'].remove(node)
                del world[node]
        meshed = list(world)
        meshes = {n: send(cl.MeshGet(session=session, node=n)).mesh for n in meshed}
        parts = {n: send(cl.CommandNodeInfo(session=session, node=n)).node
                 for n in meshed if nodes[n]['kind'] == cl.NodeKind.PART}
        shared = {}
        for node, info in parts.items():
            shared.setdefault(info.texture, []).append(node)

        most = density(meshes[MEASURE], textures[parts[MEASURE].texture])
        report, cut = [], set()
        for node, info in parts.items():
            if info.texture is None:
                continue
            mesh, texture = meshes[node], textures[info.texture]
            size = (texture.width, texture.height)
            image = Image.open(files[texture.sha256]).convert('RGBA')
            held = density(mesh, texture)

            kept = None
            box = (0, 0, *size)
            if min(y for _, y in world[node]) < CUT and max(y for _, y in world[node]) > CUT:
                kept, triangles = cropped(mesh, world[node], CUT)
                texels = [(mesh.uvs[v][0] * size[0], mesh.uvs[v][1] * size[1]) for v in kept]
                box = (max(0, int(min(x for x, _ in texels)) - 1), max(0, int(min(y for _, y in texels)) - 1),
                       min(size[0], int(max(x for x, _ in texels)) + 2), min(size[1], int(max(y for _, y in texels)) + 2))

            image, now = image.crop(box), held
            if held > most * NEAR:
                # A filter that overshoots leaves white specks where the blush's alpha steps.
                image = image.resize(tuple(max(1, round(side * most / held)) for side in image.size),
                                     Image.Resampling.HAMMING)
                now = most
            if kept is None and now == held:
                report.append((node, held, now, size, size))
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
            report.append((node, held, now, size, image.size))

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
        client.export_to(session, OUT, textures=cl.ExportTexturesWebpAuto())

    for node, before, after, was, now in sorted(report, key=lambda row: (-row[2], row[0])):
        print(f'{node:26s} {before:6.2f} -> {after:5.2f} texels per unit   {was[0]}x{was[1]} -> {now[0]}x{now[1]}')
    print(f'{OUT.relative_to(ROOT)}: {OUT.stat().st_size} bytes, from {LAN.stat().st_size}')
    poster()


if __name__ == '__main__':
    main()
