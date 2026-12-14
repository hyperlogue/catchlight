---
name: catchlight-model-from-illustration
description: Build a rigged Catchlight model from a single character illustration by splitting it with a layer-separation model (Nano Banana through the Gemini API, See-through, Ming-Image-0.2-Design-Layer) and rigging the layers with catchlight-auto-rig, or by rigging layered art directly. Use when asked to make, rig or import a model from a drawing, illustration or layered PSD.
---

# Model from an illustration

One drawing becomes a `.clm` in two stages: a **split** into semantic,
inpainted RGBA layers, then the **rig** (`catchlight-editor rig`, the command
over `catchlight-auto-rig`), which repairs the paint, meshes the parts and
fits face, body and hair motion. The rig reads See-through's layer format: a
colour PSD, or a directory holding `optimized/info.json` with one PNG per part
and `src_img.png` beside it. The rig's source is the authority on that format
and on which layer names get dedicated handling:
[`see_through.rs`](https://github.com/hyperlogue/catchlight/blob/main/crates/catchlight-auto-rig/src/see_through.rs)
and [`tags.rs`](https://github.com/hyperlogue/catchlight/blob/main/crates/catchlight-auto-rig/src/tags.rs).
A name the rig does not know is kept as its own part. This skill's
`scripts/ming_layers.py` packages numbered front-to-back layers into the
format, whichever model made them.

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

1. **Split.** When the user provides layered art (a PSD or one image per
   part), skip the split: name the layers by the rig's tags where they match,
   package them in the rig's format, and go to step 2.

   Otherwise split with a layer-separation model. It inpaints what each part
   hides, such as the face under the fringe or the body under an arm, so
   parts can move without opening holes. Layers cut by masks or segmentation
   alone carry no hidden paint, and the rigged model will most likely look
   weird as soon as it moves. Any layer-separation model can work; these
   three are tested with good results, each with its section below:
   - **Nano Banana** through the Gemini API needs no GPU: `catchlight-editor
     split` makes two paid requests and writes the rig's format.
   - **See-through** emits the rig's tags directly and runs on a consumer GPU.
   - **Ming-Image-0.2-Design-Layer** takes a prompt naming each layer, so
     you choose the parts; its validated configuration is one 80 GB GPU.

   Pick by the drawing, the hardware at hand and what the user asks for, and
   try the other when one split loses or merges parts. Done when every part
   that should move on its own sits on its own layer: look at the layers,
   not just the file list.
2. **Rig.**

   ```sh
   catchlight-editor rig <psd-or-layer-dir> -o model.clm
   ```

   `catchlight-editor rig --help` lists its options: steps it can skip and
   the mouth and closed-eye art it takes. Without that art the model has no
   mouth shapes and no drawn closed eyes. `--gpt` or `--gemini` draws both,
   and a head graph the head's turn and nod are fitted to, with up to three paid
   OpenAI or Gemini image edits; ask the user first unless they already
   cleared paid image edits. The pictures are kept beside the output: pass
   them back with `--mouth-sheet`, `--closed-eyes` and `--head-graph` to rig
   again without paying. Reading a head graph downloads a 39 MB landmark
   network once unless `CATCHLIGHT_HRNETV2` names a local copy. Only the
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

## See-through

[See-through](https://github.com/shitagaki-lab/see-through) runs from its own
checkout and Python environment; its README covers setup, scripts and
models, and the first run downloads the weights. For example, from the
checkout's root:

```sh
python inference/scripts/inference_psd_quantized.py --srcp portrait.png --save_dir out
```

That NF4 path fits in about 4 GB of VRAM. Rig `out/portrait`: the rig reads
its `optimized/` layers and picks up `src_img.png` and `head.png` beside them.

## Ming-Image-0.2-Design-Layer

The [Ming-Image](https://github.com/inclusionAI/Ming-Image) repository and
the model card of `inclusionAI/Ming-Image-0.2-Design-Layer` on Hugging Face
cover installation, inference and serving options.

1. **Prompt.** Ming decomposes into the layers a prompt names. Write it
   yourself from the drawing, starting from the character-rigging rewriter
   system prompt in the Ming-Image repository
   (`assets/layer_rigging_rewriter_system_prompt.txt`). Name each layer by
   the rig's tag when one fits, so the rig gives it that tag's handling; a
   tag may carry `-l` or `-r` for the viewer's left or right. Split parts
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
