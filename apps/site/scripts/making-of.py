"""Builds the homepage's making-of from Lan: her split layers and rigged parts as atlases,
the parts' meshes, her eyes, and the two clips.

Run it from the repository root after `cargo build --release -p catchlight-cli` and
`cargo build -p catchlight-editor-server`, with ffmpeg on PATH:

    uv run --with pillow apps/site/scripts/making-of.py
"""
import json, re, subprocess, sys, tempfile
from array import array
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'python'))
import catchlight as cl  # noqa: E402

CLI = ROOT / 'target/release/catchlight-cli'
LAN = ROOT / 'assets/characters/lan.clm'
ART = ROOT / 'assets/characters/lan'
OUT = ROOT / 'apps/site/src/made'

# Lan's drawing is 1024 by 3880 pixels at two to the world unit, and this is where the model
# keeps its top-left corner: found by matching the layers' boxes to the parts' bounds.
LEFT, TOP = -257.84, 998.17
# The head and shoulders, in the drawing's pixels.
HEAD = (60, 0, 964, 1010)
# The stage's colour in home.css, which the clips are rendered on.
STAGE = [0.890, 0.925, 0.965]
WIRE = (47, 149, 238)
# The parts whose meshes read at a clip's size; the eyelids' and shadows' would bury the face.
MESHED = re.compile(r'(back|front)-hair(-strand-\d+)?|face|neck|torso|upper-arm-[lr]-front|ears-[lr]|eyebrow-[lr]'
                    r'|nose|mouth-(upper|lower)|irides-[lr]')
# The back of the skull. It shows only the hair that fills a gap as she turns.
SKULL = 'headback'
# How much more than a layer a group of the head stands before the one behind it.
APART = {'neck': 1, 'ears': 1.5, 'eyewhite': 1, 'front-hair': 2.5}
# How far apart in layers two pieces of one sheet of hair stand, and how deep the whole head is in
# the units of home.css.
LOCK = 0.3
DEEP = 32
# One eye of the model, and how she wears it.
EYE = [12, 762, 96, 62]
WORN = [{}, {'eye_left_open': -1}, {'eye_left_open': -1, 'eye_left_smile': 1}, {'eye_left_open': -1, 'eye_left_smile': -1}]
FPS = 30


def cli(*args):
    return subprocess.run([CLI, *map(str, args)], check=True, capture_output=True, text=True).stdout


def world(x0, y0, x1, y1):
    """A box of the drawing's pixels as a render rect."""
    return [LEFT + x0 / 2, TOP - y1 / 2, (x1 - x0) / 2, (y1 - y0) / 2]


def render(model, work, name, requests, animations=None):
    spec = work / f'{name}.json'
    spec.write_text(json.dumps({'schema': 1, 'requests': requests, **({'animations': animations} if animations else {})}))
    return cli('render', model, '--spec', spec, '--out-dir', work / name)


def pack(sizes, width, pad=2):
    """Shelf packing: where each box goes, in input order, and the height they fill."""
    x = y = shelf = 0
    at = [None] * len(sizes)
    for i in sorted(range(len(sizes)), key=lambda i: -sizes[i][1]):
        w, h = sizes[i]
        if x + w + pad > width:
            x, y, shelf = 0, y + shelf + pad, 0
        at[i] = (x, y)
        x += w + pad
        shelf = max(shelf, h)
    return at, y + shelf


def webp(image, name):
    image.save(OUT / name, quality=82, method=6)


def figure():
    """The layers the split made, back to front, at 0.4 of the drawing's size."""
    scale = 0.4
    info = json.loads((ART / 'optimized/info.json').read_text())
    names = sorted(info['parts'], key=lambda name: -info['parts'][name]['depth_median'])
    height, width = info['frame_size']
    images, layers = [], []
    for name in names:
        layer = Image.open(ART / 'optimized' / f'{name}.png').convert('RGBA')
        if layer.size != (width, height):
            full = Image.new('RGBA', (width, height))
            full.paste(layer, tuple(info['parts'][name]['xyxy'][:2]))
            layer = full
        box = layer.getbbox()
        cut = layer.crop(box)
        images.append(cut.resize((round(cut.width * scale), round(cut.height * scale)), Image.LANCZOS))
        layers.append({'name': name, 'box': [box[0], box[1], box[2] - box[0], box[3] - box[1]],
                       'z': len(layers) - (len(names) - 1) / 2})
    at, tall = pack([image.size for image in images], 1024)
    atlas = Image.new('RGBA', (1024, tall))
    for layer, image, place in zip(layers, images, at):
        atlas.paste(image, place)
        layer['at'] = list(place)
    webp(atlas, 'figure.webp')
    return {'size': [width, height], 'scale': scale, 'atlas': list(atlas.size), 'layers': layers}


def drawn_parts(work, names):
    """Each part drawn at rest with its draw order and whether it shades what is under it."""
    log = render(LAN, work, 'order', {f'p-{name}': {'only_parts': [name], 'scale': 0.02} for name in names})
    drawn = {}
    # The render list of each request is printed in the requests' sorted order.
    for name, block in zip(sorted(names), log.split('Render list:')[1:]):
        found = re.search(r'z_order=(-?[\d.]+) texture=\d+ blend=(\w+)', block)
        if found:
            drawn[name] = {'z': float(found[1]), 'shade': found[2] != 'Normal'}
    return drawn


def head(work, names, drawn):
    """The parts the rig made, each drawn alone over the head, with its mesh at rest."""
    x0, y0, x1, y1 = HEAD
    # A part that multiplies draws nothing alone, so a copy of the model draws it as its own picture.
    flat = work / 'flat.clm'
    with cl.launch(root='/') as server:
        client = server.client()
        session = client.fork(client.open(LAN))
        client.apply(session, [cl.EditOpNodeSet(node=name, blend_mode=cl.BlendMode.NORMAL)
                               for name, part in drawn.items() if part['shade']])
        client.export_to(session, flat)
    base = {'rect': world(*HEAD), 'scale': 2, 'background': {'srgb': [0, 0, 0], 'alpha': 0}}
    render(flat, work, 'head', {'all': {**base, 'geometry': names},
                                **{f'p-{name}': {'extends': 'all', 'only_parts': [name], 'geometry': []}
                                   for name in drawn if name != SKULL}})
    geometry = json.loads((work / 'head/all--geometry.json').read_text())
    (ax, _, bx), (_, ay, by) = geometry['framing']['world_to_pixel']
    parts, images, coords, pairs, depths, deep = [], [], [], [], {}, -1
    for name in sorted(drawn.keys() - {SKULL}, key=lambda name: (drawn[name]['z'], name)):
        image = Image.open(work / 'head' / f'p-{name}.png').convert('RGBA')
        paint = image.getbbox()
        if not paint:
            continue
        node = geometry['nodes'][name]
        points = [(ax * x + bx, ay * y + by) for x, y, _ in node['world']]
        edges = sorted({tuple(sorted(edge)) for a, b, c in node['triangles'] for edge in ((a, b), (b, c), (c, a))})
        xs, ys = [x for x, _ in points], [y for _, y in points]
        box = (max(0, int(min(paint[0], min(xs) - 1))), max(0, int(min(paint[1], min(ys) - 1))),
               min(x1 - x0, int(max(paint[2], max(xs) + 2))), min(y1 - y0, int(max(paint[3], max(ys) + 2))))
        images.append(image.crop(box))
        coords += [round(c * 8) for x, y in points for c in (x - box[0], y - box[1])]
        pairs += [index for edge in edges for index in edge]
        # A left and right twin share a depth, and the locks of a sheet of hair fan out in it.
        group = re.sub(r'-[lr](?=-|$)', '', name)
        sheet = re.match(r'(back|front)-hair|', name)[0]
        if sheet and sheet in depths:
            deep = depths[name] = deep + LOCK
        elif group not in depths:
            deep = depths[group] = depths[sheet or group] = deep + 1 + APART.get(sheet or group, 0)
        parts.append({'name': name, 'box': [box[0], box[1], box[2] - box[0], box[3] - box[1]],
                      'z': depths[name] if name in depths else depths[group],
                      'shade': drawn[name]['shade'], 'mesh': [len(points), len(edges)]})
    for part in parts:
        part['z'] = round((part['z'] / deep - 0.5) * DEEP, 2)
    at, tall = pack([image.size for image in images], 2048)
    atlas = Image.new('RGBA', (2048, tall))
    for part, image, place in zip(parts, images, at):
        atlas.paste(image, place)
        part['at'] = list(place)
    webp(atlas, 'head.webp')
    # Every part's vertices in eighths of a pixel from its box, then every part's edges as vertex pairs.
    (OUT / 'mesh.bin').write_bytes(array('h', coords).tobytes() + array('H', pairs).tobytes())
    nodes = geometry['nodes'].values()
    return ({'size': [x1 - x0, y1 - y0], 'atlas': list(atlas.size), 'parts': parts},
            {'vertices': sum(len(node['world']) for node in nodes), 'triangles': sum(len(node['triangles']) for node in nodes)})


def lane(kind, name, keys, interpolation='Cubic'):
    return {kind: name, 'interpolation': interpolation, 'keyframes': [{'frame': frame, 'value': value} for frame, value in keys]}


def blinks(at, length):
    # A control's -1 is its param's low stop: the closed eye.
    keys = [(0, 0)]
    for frame in at:
        keys += [(frame - 3, 0), (frame, -1), (frame + 2, -1), (frame + 6, 0)]
    return [lane('control', eye, keys + [(length - 1, 0)], 'Linear') for eye in ('eye_left_open', 'eye_right_open')]


def clips():
    """Lan speaking in close-up, and turning her head."""
    talk = 150
    said = [('aa', 24), ('iy', 42), ('uw', 60), ('eh', 78), ('ow', 96)]
    brows = [(0, 0), (24, 0.5), (96, 0.3), (120, 0), (talk - 1, 0)]
    move = 190
    yaw = [(0, 0), (34, -0.85), (82, 0.85), (122, 0), (move - 1, 0)]
    return {
        'talk': {'name': 'talk', 'timestep': 1 / FPS, 'length': talk, 'lanes': [
            *[lane('viseme', viseme, [(0, 0), (at - 9, 0), (at, 1), (at + 9, 0), (talk - 1, 0)], 'Linear') for viseme, at in said],
            *blinks([8, 122], talk),
            lane('control', 'head_roll', [(0, 0), (40, 0.12), (90, -0.1), (130, 0), (talk - 1, 0)]),
            lane('control', 'brow_left_height', brows),
            lane('control', 'brow_right_height', brows),
        ]},
        'move': {'name': 'move', 'timestep': 1 / FPS, 'length': move, 'lanes': [
            lane('control', 'head_yaw', yaw),
            lane('control', 'head_pitch', [(0, 0), (34, 0.3), (58, -0.35), (82, 0.25), (122, 0), (move - 1, 0)]),
            lane('control', 'head_roll', [(0, 0), (34, -0.25), (82, 0.25), (122, 0), (move - 1, 0)]),
            lane('control', 'body_yaw', [(frame, value * 0.45) for frame, value in yaw]),
            lane('control', 'eye_left_gaze_x', [(frame, value * 0.6) for frame, value in yaw]),
            lane('control', 'eye_right_gaze_x', [(frame, value * 0.6) for frame, value in yaw]),
            *blinks([18, 104, 160], move),
            lane('expression', 'happy', [(0, 0), (124, 0), (138, 1), (168, 1), (182, 0), (move - 1, 0)], 'Linear'),
        ]},
    }


def meshed(job):
    """One frame of the head's turn with the posed meshes over it."""
    frames, index, count, order = job
    geometry = json.loads((frames / f'move--{index:06d}--geometry.json').read_text())
    (ax, _, bx), (_, ay, by) = geometry['framing']['world_to_pixel']
    frame = Image.open(frames / f'move--{index:06d}.png').convert('RGBA')
    # Lines are drawn at twice the size and reduced, which smooths them.
    lines = Image.new('RGBA', (frame.width * 2, frame.height * 2))
    pen = ImageDraw.Draw(lines)
    for name in order:
        node = geometry['nodes'][name]
        points = [((ax * x + bx) * 2, (ay * y + by) * 2) for x, y, _ in node['world']]
        for a, b in {tuple(sorted(edge)) for t in node['triangles'] for edge in ((t[0], t[1]), (t[1], t[2]), (t[2], t[0]))}:
            pen.line([points[a], points[b]], fill=(*WIRE, 255), width=2)
    lines = lines.resize(frame.size, Image.LANCZOS)
    # The mesh fades in as the clip starts and out before the clean pass takes over.
    shown = min(1, index / 14, (count - 1 - index) / 14) * 0.62
    lines.putalpha(lines.getchannel('A').point(lambda alpha: int(alpha * shown)))
    Image.alpha_composite(frame, lines).convert('RGB').save(frames / f'mesh--{index:06d}.png')


def encode(inputs, graph, crf, name):
    subprocess.run(['ffmpeg', '-v', 'error', '-y', *inputs, '-filter_complex',
                    f'{graph}scale=out_color_matrix=bt709:out_range=tv,format=yuv420p',
                    '-c:v', 'libx264', '-preset', 'veryslow', '-crf', str(crf), '-color_primaries', 'bt709',
                    '-color_trc', 'bt709', '-colorspace', 'bt709', '-movflags', '+faststart', '-an', OUT / name], check=True)


def film(work, names, drawn):
    background = {'srgb': STAGE, 'alpha': 1}
    video = {'format': 'mkv', 'keep_frames': True}
    face, bust = world(232, 190, 792, 862), world(162, 10, 862, 850)
    render(LAN, work, 'clips', {
        'talk': {'rect': face, 'scale': 640 / face[2], 'background': background, 'video': video,
                 'animation': {'source': 'spec', 'name': 'talk'}},
        'move': {'rect': bust, 'scale': 720 / bust[2], 'background': background, 'video': video,
                 'animation': {'source': 'spec', 'name': 'move'}, 'geometry': names},
    }, clips())
    frames = work / 'clips'
    count = len(list(frames.glob('move--*--geometry.json')))
    order = sorted(filter(MESHED.fullmatch, drawn), key=lambda name: drawn[name]['z'])
    with ProcessPoolExecutor() as pool:
        list(pool.map(meshed, [(frames, index, count, order) for index in range(count)], chunksize=4))
    rate = ['-framerate', str(FPS)]
    encode([*rate, '-i', frames / 'talk--%06d.png'], '[0]', 25, 'talk.mp4')
    # The head turns once with its meshes shown and once clean.
    encode([*rate, '-i', frames / 'mesh--%06d.png', *rate, '-i', frames / 'move--%06d.png'],
           '[0][1]concat=n=2:v=1:a=0,', 29, 'move.mp4')
    webp(Image.open(frames / 'talk--000000.png').convert('RGB'), 'talk.webp')
    webp(Image.open(frames / f'move--{count - 1:06d}.png').convert('RGB'), 'move.webp')


def cards(work):
    """The mouths the image model drew for the rig, and an eye that the rig opens and shuts."""
    mouths = Image.open(ART / 'mouth-sheet.png').convert('RGB')
    webp(mouths.resize((540, round(540 * mouths.height / mouths.width)), Image.LANCZOS), 'mouths.webp')
    gap, width = 6, 267
    height = round(width * EYE[3] / EYE[2])
    render(LAN, work, 'eyes', {f'eye-{at}': {'rect': EYE, 'scale': 4 * width / EYE[2], 'controls': worn}
                               for at, worn in enumerate(WORN)})
    eyes = Image.new('RGB', (2 * width + gap, 2 * height + gap), 'white')
    for at in range(len(WORN)):
        eye = Image.open(work / 'eyes' / f'eye-{at}.png').convert('RGB').resize((width, height), Image.LANCZOS)
        eyes.paste(eye, (at % 2 * (width + gap), at // 2 * (height + gap)))
    webp(eyes, 'eyes.webp')


def main():
    OUT.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        bounds = json.loads(cli('bounds', LAN))
        names = sorted(bounds['parts'])
        drawn = drawn_parts(work, names)
        parts, counts = head(work, names, drawn)
        made = {'figure': figure(), 'head': parts, 'counts': {
            **counts, 'parts': len(names), 'params': len(bounds['pose']),
            'visemes': len(json.loads(cli('viseme', 'list', LAN))['visemes']),
        }}
        made['counts']['layers'] = len(made['figure']['layers'])
        (OUT / 'made.json').write_text(json.dumps(made, separators=(',', ':')) + '\n')
        cards(work)
        film(work, names, drawn)


if __name__ == '__main__':
    main()
