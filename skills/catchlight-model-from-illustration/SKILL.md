---
name: catchlight-model-from-illustration
description: Build a Catchlight character project or model from an illustration or a segmented layer directory. Use when asked to split, rig or import character artwork.
---

# Model from an illustration

Start with one straight-alpha PNG per moving piece and a reference
`drawing.png` at canvas resolution. The rig reads `layers.json` in the
same directory. Its `world` is [width, height]. List `layers` back to front,
each with a unique `name`, a `file` and a `place` of [left, top, width, height]
in drawing pixels. See the
[auto-rig README](../../crates/catchlight-auto-rig/README.md) for the full format.

Use `torso` and `pelvis`. Separate `upper-arm`, `forearm`, `hand`, `thigh`,
`shin` and `foot` with the character's `-l` and `-r` suffixes. When available,
include `joints` keyed by `shoulder-l`, `elbow-l`, `wrist-l`, `hip-l`,
`knee-l`, `ankle-l` and their right equivalents, each with an [x, y] pivot.
Keep `front hair`, `back hair`, `fringe`, `ponytail`, `side-hair-l` and
`side-hair-r` distinct. A neutral `mouth` layer plus a `mouths` map with an
`open` PNG suffices for lip sync. Supply `blinks` as a pair of closed-eye
PNGs, character left first.

The rig needs `catchlight-editor`; the checks need `catchlight-cli` and a GPU
it can render on. If `catchlight-editor` is not on `PATH`, run the latest
release with npm and use that prefix wherever this skill says
`catchlight-editor`:

```sh
npx --yes @catchlight/editor@latest rig --help
```

`catchlight-cli` is not on npm; install it with `cargo install catchlight-cli`.

Keep the drawing, the split and the model together in one working directory.

## Steps

1. **Split.** If the user has layered artwork, export its pieces in the
   directory format above and go to step 2.

   Otherwise split with a layer-separation model. It inpaints what each part
   hides, such as the face under the fringe or the body under an arm, so
   parts can move without opening holes. Layers cut by masks or segmentation
   alone carry no hidden paint, and the rigged model will most likely look
   weird as soon as it moves. Choose a splitter according to the hardware available.
   - **Nano Banana** through the Gemini API needs no GPU: `catchlight-editor
     split` makes two paid requests and writes the rig's format.
   - **Ming-Image-0.2-Design-Layer** takes a prompt naming each layer, so
     you choose the parts; its validated configuration is one 80 GB GPU.

   Pick by the drawing, the hardware at hand and what the user asks for, and
   try the other when one split loses or merges parts. Done when every part
   that should move on its own sits on its own layer: look at the layers,
   not just the file list.
2. **Rig.**

   ```sh
   catchlight-editor rig portrait-layers -o model.clm
   ```

   `catchlight-editor rig --help` lists its options: steps it can skip and
   the mouth and closed-eye art it takes. Without that art the model has no
   mouth shapes and no drawn closed eyes. `--gpt` or `--gemini` draws both,
   and a head graph the head's turn and nod are fitted to, with up to three paid
   OpenAI or Gemini image edits; ask the user first unless they already
   cleared paid image edits. The pictures are kept beside the output: pass
   them back with `--mouth-sheet`, `--closed-eyes` and `--head-graph` to rig
   again without paying. The editor asks before downloading the 39 MB face
   landmark model from Hugging Face. Unattended runs need a cached model
   or a local copy named by `CATCHLIGHT_HRNETV2`. Only the
   user sets the key
   (`catchlight-editor config set-key [--gemini]`); never ask for the key
   itself. Done when the `.clm` is written.
3. **Rest pose.** The model at its defaults must render as the original
   drawing. Frame it with the overall box from
   `catchlight-cli bounds model.clm` and render with `catchlight-cli render`.
   Compare it with the drawing side by side and as a pixel diff. Done when
   every difference has a reason you can name, such as a repaired hole or a
   tucked strand.
4. **Motion.** Render poses across the model's params (`catchlight-cli render
   --help` lists the ways to set them) and judge each by eye against the
   drawing's style. Done when each param moves the parts it names and nothing
   tears or shows a hole.
5. **Humanoid controls.** Read `catchlight-cli humanoid list model.clm`. If
   standard controls are unmapped while the model has params for them, map
   them with `catchlight-cli humanoid map`, and mark zones and landmarks the
   model supports, setting each stop by rendering the control on the model. Done
   when `humanoid list` shows no warnings and every control left unmapped
   has no param to drive.

When a step fails, fix the cause where it lives: the layers (repaint,
merge, split, rename or reorder them, or split again) or the rig options.
When the layers are right and the rig still handles them badly, tell the
user what fails and on which layers, so it can be reported to
[Catchlight](https://github.com/hyperlogue/catchlight/issues).

## Nano Banana

```sh
catchlight-editor split portrait.png -o portrait-layers
```

Two paid Gemini requests, about four minutes together: the body's layers,
then the face's from the body's head layer. Ask the user first unless they
already cleared paid image requests; only the user sets the key
(`catchlight-editor config set-key --gemini`). The drawing should show one
character, standing, on a plain background. What each request returned is
kept in the output's `body` and `face`; when one of them is good and the
other is not, pass the good one back with `--body` or `--face` and only the
other is requested again. `catchlight-editor split --help` lists the rest.
Then rig `portrait-layers`.

## Ming-Image-0.2-Design-Layer

The [Ming-Image](https://github.com/inclusionAI/Ming-Image) repository and
the model card of `inclusionAI/Ming-Image-0.2-Design-Layer` on Hugging Face
cover installation, inference and serving options.

1. **Prompt.** Ming decomposes into the layers a prompt names. Write it
   yourself from the drawing, starting from the character-rigging rewriter
   system prompt in the Ming-Image repository
   (`assets/layer_rigging_rewriter_system_prompt.txt`). Use the piece names above. Split parts
   the motion needs apart, such as eye whites, irises and lashes for blinks
   and gaze, as far as the drawing's size allows. Keep the format
   `Layer N: <name>. <one sentence>`, front to back; a layer named
   `Background` is dropped when packaging.
2. **Decompose** with the repository's `infer.py --task layer-decompose`,
   passing the drawing and the prompt.
3. **Package** the output for the rig, in the Ming environment:

   ```sh
   python scripts/ming_layers.py --drawing portrait.png --prompt prompt.txt \
     --layers out --out portrait-layers
   ```

   Then rig `portrait-layers`.
