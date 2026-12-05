---
name: model-from-illustration
description: Build a rigged Catchlight model from a single character illustration by splitting it with a layer-separation model (See-through, Ming-Image-0.2-Design-Layer) and rigging the layers with catchlight-auto-rig, or by rigging layered art directly. Use when asked to make, rig or import a model from a drawing, illustration or layered PSD.
---

# Model from an illustration

One flat drawing becomes a `.clm` in two stages: a **split** into semantic,
inpainted RGBA layers, then the **rig** (`catchlight-editor rig`, the
command over `catchlight-auto-rig`), which repairs the paint, meshes the parts
and fits face, body and hair motion. The rig reads only See-through's layer
format: a colour PSD, or a directory holding `optimized/info.json` with one
PNG per part and `src_img.png` beside it. Every split, and any layered art
the user provides, reaches the rig in that format; `scripts/ming_layers.py`
packages numbered front-to-back layers into it.

Keep the drawing, the split and the model together in a working directory
outside this repository.

## Steps

1. **Split.** When the user provides layered art (a PSD or one image per
   part), skip the split: rename the layers to See-through tags, package them
   in the rig's format, and go to step 2.

   Otherwise split with a layer-separation model. It inpaints what each part
   hides, such as the face under the fringe or the body under an arm, so
   parts can move without opening holes. Layers cut by masks or segmentation
   alone carry no hidden paint, and the rigged model will most likely look
   weird as soon as it moves. Any layer-separation model can work; these two
   are tested with good results, each with its section below:
   - **See-through** by default: its tags are exactly what the rig reads,
     and it runs on an 8 GB GPU.
   - **Ming-Image-0.2-Design-Layer** when the user asks for it, or when the
     See-through split loses or merges parts the rig needs (front and back
     hair, face, eyes, mouth). It needs a CUDA GPU with about 80 GB.

   Done when the layer directory or PSD exists and every visible part of the
   drawing sits on its own layer: look at the layers, not just the file list.
2. **Rig.**

   ```sh
   catchlight-editor rig <psd-or-layer-dir> -o model.clm
   ```

   `catchlight-editor rig --help` lists the steps it can skip and the mouth
   and closed-eye art it takes. Without that art the model has no mouth
   shapes and no drawn closed eyes. `--gpt` draws both with two paid OpenAI
   image edits; ask the user first unless they already cleared paid image
   edits. Only the user sets the key (`catchlight-editor config set-key`);
   never ask for the key itself. Done when the `.clm` is written.
3. **Rest pose.** The model at its defaults must render as the original
   drawing. Frame it with the overall box from
   `catchlight-cli bounds model.clm` and render:

   ```sh
   catchlight-cli render model.clm -o rest.png --rect=<x0>,<y0>,<w>,<h> --scale <s>
   ```

   Compare it with the drawing side by side and as a pixel diff. Done when
   the only differences are ones you can name (a repaired hole, a tucked
   strand); a missing part, a wrong depth order or a seam sends you back to
   the split.
4. **Motion.** Render poses with `--set <param>=<value>` across head turn,
   body lean, blink, gaze, brows and mouth, and judge each by eye against the
   drawing's style. Done when every param group moves the parts it names and
   nothing tears or shows a hole.
5. **Humanoid controls.** The rig writes params but no control mappings.
   `catchlight-cli humanoid list assets/characters/tang-yue.clm` shows a
   finished mapping: copy the control → param pairs and stops for each param
   your model has, with `catchlight-cli humanoid map`, then mark the `head`
   and `full_body` zones and the `chest` and `waist` landmarks the same way.
   Done when `humanoid list` on your model shows no warnings and leaves
   unmapped only controls whose params the model lacks.

## See-through

[See-through](https://github.com/shitagaki-lab/see-through) runs from its own
checkout and Python environment; its README covers setup, and the first run
downloads the weights. From the checkout's root:

```sh
python inference/scripts/inference_psd_quantized.py --srcp portrait.png --save_dir out
```

The NF4 path fits in about 4 GB of VRAM and takes minutes per image on a
consumer GPU. Rig `out/portrait`: the rig reads its `optimized/` layers and
picks up `src_img.png` and `head.png` beside them.

## Ming-Image-0.2-Design-Layer

Install the [Ming-Image](https://github.com/inclusionAI/Ming-Image) repository
on the GPU host. Its weights are
`inclusionAI/Ming-Image-0.2-Design-Layer` on Hugging Face.

1. **Prompt.** Ming decomposes into the layers a prompt names. Write it
   yourself, following the character-rigging rewriter system prompt in the
   Ming-Image repository's `assets/layer_rigging_rewriter_system_prompt.txt`,
   with two changes so the layers reach the rig:
   - Name every layer by its See-through tag: `front hair`, `back hair`,
     `face` (the skin base), `eyewhite`, `irides`, `eyelash`, `eyebrow`,
     `mouth`, `nose`, `ears`, `neck`, `topwear`, `handwear` (arms and hands),
     `bottomwear`, `legwear` (legs with their footwear), and the accessory
     tags. A tag may carry `-l` or `-r` for the viewer's left or right.
   - Always split the eyes into `eyewhite`, `irides` and `eyelash`: blinks and
     gaze need them apart.

   Keep the format `Layer N: <tag>. <one sentence>`, front to back, with
   `Background` last.
2. **Decompose.**

   ```sh
   python infer.py --model inclusionAI/Ming-Image-0.2-Design-Layer \
     --task layer-decompose --input-image portrait.png --prompt prompt.txt \
     --attn-implementation flash_attention_2 --resolution 1024 --output-dir out
   ```

3. **Package** the output for the rig, in the Ming environment:

   ```sh
   python scripts/ming_layers.py --drawing portrait.png --prompt prompt.txt \
     --layers out --out portrait-layers
   ```

   Then rig `portrait-layers`.
