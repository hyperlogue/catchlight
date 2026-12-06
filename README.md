<p align="center">
  <img src="assets/title.jpg" alt="Catchlight: 2.5D character animation, featuring Lan" width="960">
</p>

# Catchlight

[![crates.io](https://img.shields.io/crates/v/catchlight.svg?color=72bffb)](https://crates.io/crates/catchlight)
[![npm](https://img.shields.io/npm/v/%40catchlight%2Fplayer.svg?color=72bffb)](https://www.npmjs.com/package/@catchlight/player)
[![license: MIT / Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue.svg)](#license)
[![live demo](https://img.shields.io/badge/live-demo-72bffb)](https://hyperlogue.github.io/catchlight/)

Catchlight is an open-source software stack for 2.5D character animation. It
simulates 3D movement by deforming 2D layers with triangle meshes, hair physics,
live lip sync, and auto-rigging, running on WebGPU, WebGL2, and Rust.

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/hero.avif">
    <img src="assets/hero.webp" alt="Catchlight 2.5D animation: one illustration split into 14 layers, deformed by a 30,529-vertex mesh, with parameter-driven expressions" width="840">
  </picture>
</p>

## Live demos

You can try Catchlight in your browser without installing anything. Each demo
loads Lan:

| Demo | What it does | Link |
| --- | --- | --- |
| **Editor** | Inspect Lan's layers, meshes, and parameters, and pose the character. | [Open editor](https://hyperlogue.github.io/catchlight/?demo=editor) |
| **Face tracking** | Follow your head, blinks, and shoulder posture locally through your camera. | [Try face tracking](https://hyperlogue.github.io/catchlight/?demo=face) |
| **Lip sync** | Drive Lan's mouth from sample voices (English, Japanese, Chinese) or your microphone. | [Try lip sync](https://hyperlogue.github.io/catchlight/?demo=lipsync) |

## Highlights

### Auto-rig from layered art

Start from a character split with
[See-through](https://github.com/shitagaki-lab/see-through) (a PSD or layer
folder) and click **Import from layers** in the editor, or run
`catchlight-editor rig`. Catchlight builds the meshes, head and body turns,
hair motion, blinks, eye catchlights, and 21 lip-sync visemes for you. Every
layer stays editable afterwards.

<p align="center">
  <img src="assets/editor-autorig.png" alt="Import from layers dialog in Catchlight Editor showing a 16-layer folder, rigging options, and mouth and closed-eye settings" width="640">
</p>

### Visual editor

Run `npx @catchlight/editor` to open the editor locally in your browser. You
can browse the layer tree, pose parameters and expressions, edit meshes, and
pin review threads to parts of the model.

<p align="center">
  <img src="assets/editor-overview.png" alt="Catchlight Editor showing the Structure tree, character canvas with a mesh overlay, Keypoints dock, and Properties panel" width="840">
</p>

### Audio lip sync

`startLipSync` drives a character's mouth from a microphone, a live call, or an
`<audio>` or `<video>` element, with no transcript required. A 27 KB neural
model predicts mouth shapes directly from sound with around 50 ms of latency,
across languages.

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/lip-sync.avif">
    <img src="assets/lip-sync.webp" alt="Catchlight audio lip sync showing live vowel activations across English and Chinese" width="540">
  </picture>
</p>

```ts
import { Player, startLipSync } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

await init();
const player = await Player.create(wasm, canvas, await (await fetch('/character.clm')).arrayBuffer());
startLipSync(player); // microphone, live call, or <audio>/<video>
```

## Quick start

With Node.js 18 or newer, run the editor:

```sh
npx @catchlight/editor                 # start the editor
npx @catchlight/editor character.clm   # or open a model
```

It runs on your computer and opens in your browser. Press Ctrl-C to stop it. To
try it without installing anything, use the
[browser demo](https://hyperlogue.github.io/catchlight/).

To install the `catchlight-editor` command instead, use one of:

```sh
npm install -g @catchlight/editor
cargo install catchlight-editor
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS and Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
```

Coding agents can work in the open editor with you. With that command
installed, an agent can run `catchlight-editor node tree`, for example. Give
your agent the skill:

```sh
npx skills add hyperlogue/catchlight --skill edit-catchlight-model --global
```

Two more skills let an agent build a model from a single drawing
(`catchlight-model-from-illustration`) and film a model into a video
(`film-with-catchlight-model`); add them the same way.

## What to use

| To do this | Use |
| --- | --- |
| Create or edit characters | `npx @catchlight/editor` |
| Rig a character from See-through layers | "Import from layers" in the editor, or `catchlight-editor rig` |
| Play characters on a web page | [`@catchlight/player`](packages/player/README.md) |
| Put the editor in a React app | [`@catchlight/editor-web`](packages/editor-web/README.md) |
| Build your own web editor without React | [`@catchlight/editor-core`](packages/editor-core/README.md) |
| Play characters in a Rust app | [`catchlight`](crates/catchlight/README.md), with the `wgpu` feature to draw them |
| Play characters in a Bevy game | [`catchlight`](crates/catchlight/README.md) with the `bevy` feature |
| Rig See-through layers from Rust | [`catchlight-auto-rig`](crates/catchlight-auto-rig/README.md) |
| Inspect, change or render `.clm` files from scripts | [`catchlight-cli`](crates/catchlight-cli/README.md) |
| Control an editor server from Python | the [Python client](python/README.md) |

### npm packages

Each library builds on the one before it:

```text
@catchlight/player  <-  @catchlight/editor-core  <-  @catchlight/editor-web
```

- **`@catchlight/player`** loads and plays characters, with lip sync and camera
  framing. **`@catchlight/player-webgpu`** provides the same API with a smaller
  runtime for browsers with WebGPU.
- **`@catchlight/editor-core`** adds editor sessions, backends and storage. Its
  WASM module includes the player's, so load only this one when editing.
- **`@catchlight/editor-web`** adds the React editor, its default theme, and the
  hooks and unstyled parts to build your own. Install it with `editor-core`,
  `player`, `react` and `react-dom`.
- **`@catchlight/editor`** is the ready-to-run editor, not a library. npm also
  installs the `@catchlight/editor-<os>-<cpu>` package for your platform; don't
  install those yourself.

`@catchlight/core` is now `editor-core` for editing, or `player` for playback
only. `@catchlight/react` and `@catchlight/editor-ui` are now `editor-web`.

### Rust crates

Most Rust apps only need `catchlight`:

```toml
[dependencies]
catchlight = { version = "0.8", features = ["wgpu"] }
```

Leave out `wgpu` to animate models without drawing them. Use `bevy` instead for
Bevy; it includes `wgpu`.

| Crates | Purpose |
| --- | --- |
| `catchlight` | The main crate for apps. It re-exports the core and extension crates, plus `wgpu` and `bevy` when enabled. |
| `catchlight-core` | Loads, poses and animates models. |
| `catchlight-extension-animations`, `-expressions`, `-humanoid` | Animation clips; expressions and lip sync; and standard humanoid controls. |
| `catchlight-wgpu`, `catchlight-bevy` | Drawing with wgpu, and the Bevy plugin. |
| `catchlight-auto-rig` | Turns See-through layers into a rigged model. |
| `catchlight-cli` | Command-line tool for `.clm` files. It doesn't need the editor. |
| `catchlight-editor` | The editor app, the same program that `npx @catchlight/editor` runs. |
| `catchlight-editor-core`, `-protocol`, `-server`, `-cli` | Editing tools, message types, the editor server and its command-line client, for building your own editor tools. |

## Browser demos

The landing page offers an editor demo (`?demo=editor`), a face-tracking demo
(`?demo=face`), and a lip-sync demo (`?demo=lipsync`). All three preload Lan
from `tests/models/lan.clm`. Face tracking also follows shoulder posture. It
starts only after clicking **Start camera**, processes frames locally, and
downloads MediaPipe assets from Google and jsDelivr. It requires HTTPS (or
localhost) and camera permission; stopping or leaving the tab releases the
camera. Tracking poses an ephemeral model without saving changes. Fetch Git LFS
objects before building. The empty-state starter action reopens the same model.
`CATCHLIGHT_LOCAL_MODEL` can override it for loopback development only;
production always bundles the repository model.

## Acknowledgement

Catchlight is heavily inspired by
[inochi2d](https://github.com/Inochi2D/inochi2d) and
[inox2d](https://github.com/Inochi2D/inox2d). The project began as an
attempt to show inochi2d models on WebGPU and has since grown its own model
format and semantics; `catchlight-importer` converts inochi2d models.

[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) lists which modules the
derivation reaches, and retains the upstream licences.

## License

### Models and images

All `.clm` model files and image assets, including PNG (`.png`), JPEG
(`.jpg`, `.jpeg`), WebP (`.webp`), and AVIF (`.avif`) files, are dedicated to
the public domain under
[CC0 1.0 Universal](https://creativecommons.org/publicdomain/zero/1.0/)
(`CC0-1.0`), unless a different license is explicitly stated for a particular
file.

By contributing a model file or image asset, you agree to release it under
CC0-1.0 unless you explicitly identify a different license for that file when
you contribute it.

### Software

The software is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any software contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.
