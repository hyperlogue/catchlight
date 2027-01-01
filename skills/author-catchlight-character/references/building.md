# Building the first model

A character the person starts from a brief comes with its character job:
the drawing or layers they handed over, kept in the project with every
later version, picture and paid reply. Build in the job, so every re-rig
starts from what it keeps.

```sh
catchlight-editor-cli character-job get
```

It lists the job's files and their versions, the layer sets, each paid
unit with its price, what a run of the whole job would ask for, the rig
settings and who set them. A session with no job yet needs a project
first: `save /absolute/path/character.clp`, then `character-job create
--drawing portrait.png` or `--layers <PSD, See-through folder or layer
folder>`. `image-model` says which model draws and where its key comes
from; `draw` makes one picture outside any job.

## Layers

The rig needs one layer for each part that moves on its own, with the paint
it hides filled in (the face under the fringe, the body under an arm).
Layers cut by a mask alone carry no hidden paint and open holes in motion.

- Layers in the brief: go on to the rig.
- A drawing only: split it with the job's paid `body` and `face` units,
  about four minutes. A paid unit spends the person's money on their own
  key; `character-job get` says what a run asks for.

  ```sh
  catchlight-editor-cli character-job run body face --wait
  ```

  `run` answers at once unless `--wait`; `cancel` stops it and keeps what
  was paid for.

Look at the layers before you rig: `character-job copy layers/ --out
composite.png` puts them together, and `copy "layers/<tag>" --out x.png`
writes one on the canvas (tags are the names after `layers/` in `get`).
Done when every part that should move alone is on its own layer.

A layer folder, as `catchlight-editor rig` reads it, is `layers.json` with
`world` [width, height] and `layers` back to front, each with a unique
`name`, a `file` and a `place` of [left, top, width, height] in drawing
pixels, beside `drawing.png` and the PNGs. With `-l` and `-r` for each
side:

- Required: `face` alone. The rig refuses a folder without it, or with a
  name it does not know.
- `eyewhite`, `irides` and `eyelash` for each eye shown; without its
  `eyewhite` an eye cannot blink or look. Give a hidden eye none of them,
  and the eyepatch or blindfold as `eyewear`.
- `mouth`, `neck` and `torso` where the drawing has them. Without a `mouth`
  the character cannot speak.
- Each arm is one piece (`arm`), two (`arm`, `hand`) or three (`upper-arm`,
  `forearm`, `hand`), as the person likes; each leg is `leg`, `leg` and
  `foot`, or `thigh`, `shin` and `foot`. The rig cuts a whole limb at its
  joints, which then bend only slightly: use three pieces, with the hidden
  paint under each joint drawn, where an arm has to gesture.
- `joints` may give `shoulder-l`, `elbow-l`, `wrist-l`, `hip-l`, `knee-l`,
  `ankle-l` and the right ones as [x, y]. Mark them on a limb drawn bent.
- `pelvis`, `eyebrow`, `ears` and `nose` where the drawing has them, and
  `front hair`, `back hair`, `fringe`, `ponytail`, `side-hair-l` and
  `side-hair-r` apart.
- Anything else under a name of its own, with a `tag` such as `objects`.
- A hair layer may give `hair_sway`, a grey PNG over its `place`: black
  where hair is held to the head or tied and must not swing, white at free
  tips, a smooth ramp between, transparent where the rig should guess.
- `hair_strands`, beside `layers`, may name a PNG over the whole drawing with
  each lock of hair in a flat colour of its own. Give one when a lock breaks
  in its middle (playbooks.md, "A lock of hair breaks").
- The `torso` layer may give `body_parts`, a PNG over its `place` in flat
  colours that say which paint is trunk, arm, hand, held thing or cape, with a
  thin line where an arm meets the body, black if the arm is in front and
  white if the body is. Give one when the body and its arms are drawn in one
  piece (playbooks.md, "The arms do not move").
- A garment may give `cloth_sway`, a grey PNG over its `place`: black where
  it goes with the body, a smooth ramp to white at each free end. The rig
  cuts those pieces out and lets them swing (playbooks.md, "Loose cloth is
  stiff").

Leave the chin's shadow painted on `neck`: the rig lifts it onto a
`neck-shadow` part that follows the jaw. Paint the face, ears and clothes
without the shadow of the hair: the rig finds it in the drawing and gives it
`hair-shadow` parts that swing with the strands. Leave the gloss on the front
hair: the rig lifts it off and lets it slide as the head moves. Leave out an
ear that a turned head hides: the rig paints it like the other one. The
[auto-rig README](../../../crates/catchlight-auto-rig/README.md) has the
full format. A See-through export paints each arm whole, sleeve to
fingertips, on its `handwear` layer; the rig cuts it into upper arm,
forearm and hand itself. When the rig's reply has a note that an arm is
only a hand, give a layer folder with the arm pieces cut apart
(playbooks.md, "The arms do not move").

## Fixing a layer

Fix a wrong layer in the job, not in the model, so every later rig starts
from the fix. When the layer's colours are off, repaint it from the
drawing:

```sh
catchlight-editor-cli character-job repaint "layers/eyelash-l" --preview before-after.png
catchlight-editor-cli character-job repaint "layers/eyelash-l" --rig
```

`character-job repaint` gives the drawing's colour to each texel the layer
alone shows at rest, leaving those any layer above or rig shadow paints
over (its reply names them), and makes the result current; `--preview`
draws before and after, `--box x0,y0,x1,y1` limits it to part of the
canvas. For any other fix, copy the
layer (`character-job copy "layers/<tag>" --out layer.png`), edit it, give
it back (`character-job give "layers/<tag>=layer.png" --rig`). `give
layers/=<folder>` replaces the whole set with a PSD, a See-through folder
or a layer folder. A texture you gave a part in the model (`texture add`)
survives a re-rig while the rig draws that part as before, and the copies
the rig cuts from it (an arm's reach and front pieces) are rebuilt from
yours.

## Mouth shapes

Layers are enough. Without a mouth sheet the rig parts the drawn mouth line
into lips with a cavity, teeth and tongue. For drawn mouth shapes, run the
paid unit `mouth_sheet`, or give a picture the person has: `character-job
give mouth_sheet=mouths.png`. The resting mouth then takes most of its form
from the sheet, along the drawn line and in the drawn colours:
`--tune mouth_picture=0` keeps it as it is drawn. The eyes need no picture:
they shut with their own lash.

## Rig settings

`character-job set` changes what the next rig does: `--blush`,
`--hair-shadow` and `--clothing-shadows` (each `on|off`), and
`--tune KEY=VALUE` (`KEY=default` drops one). `get --tuning` lists
every tuning key with its range and what it does. The ones playbooks.md
uses: `brow_scale`, `gaze_x`, `gaze_y`, `turn_degrees`, `nod_degrees`,
`roll_degrees`, `body_turn_degrees` and `body_roll_degrees`.

## Rig

```sh
catchlight-editor-cli character-job rig --note "first rig from the brief's layers"
catchlight-editor-cli humanoid list
```

A rig takes about half a minute and is one undoable edit, made after
saving the model as an automatic version when that is needed (`version
list --all` shows those). It maps every
standard control the art allows, the shoulder, elbow, wrist, knee and
ankle ones included, and marks the `head`, `face` and `full_body` zones
and the `chest` and `waist` landmarks that frame the clips and `clip
render --focus`. The head zone leaves out hair that hangs below the chin.
Read the rig's notes: one names the arm copies, `upper-arm-l` behind the
body, `upper-arm-l-front` in front of it and `upper-arm-l-reach`, which
fades in as the arm reaches in; `preview --keep <id>` shows one alone.

## Outside the Editor

The app splits and rigs without a window, for a standalone project to
open in the Editor afterwards:

```sh
catchlight-editor split portrait.png -o portrait-layers   # two paid Gemini requests
catchlight-editor rig portrait-layers -o character.clp
catchlight-editor-cli session open /absolute/path/character.clp
```

`catchlight-editor rig --help` and `split --help` list the options. If
`catchlight-editor` is not on `PATH`, use `npx --yes
@catchlight/editor@latest` in its place. Only the person sets a key (`catchlight-editor
config set-key [--gemini]`); never ask for the key itself.

## Ming-Image-0.2-Design-Layer

[Ming-Image](https://github.com/inclusionAI/Ming-Image) decomposes a
drawing into the layers a prompt names; its validated setup is one 80 GB
GPU. The repository and the model card of
`inclusionAI/Ming-Image-0.2-Design-Layer` cover installation and serving.

1. Write the prompt from the drawing, starting from the repository's
   `assets/layer_rigging_rewriter_system_prompt.txt`, one line per layer
   front to back: `Layer N: <name>. <one sentence>`, with the piece names
   above. Split eye whites, irises and lashes apart where the drawing's
   size allows. A layer named `Background` is dropped.
2. Run the repository's `infer.py --task layer-decompose` with the drawing
   and the prompt.
3. Package the output, in the Ming environment, then give the folder as
   `layers/` or rig it:

   ```sh
   python scripts/ming_layers.py --drawing portrait.png --prompt prompt.txt \
     --layers out --out portrait-layers
   ```

When the layers are right and the rig still handles them badly, tell the
person which layers fail and how, so it can be reported at
<https://github.com/hyperlogue/catchlight/issues>.
