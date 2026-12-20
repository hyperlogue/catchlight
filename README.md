<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <img src="assets/title.jpg" alt="Catchlight: 2.5D character animation" width="960">
  </a>
</p>

<p align="center">
  <strong>English</strong> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.ja.md">日本語</a>
</p>

# Catchlight

[![live demo](https://img.shields.io/badge/live%20demo-try%20it-1c6db5?style=for-the-badge)](https://catchlight.hyperlogue.tech/)
[![stars](https://img.shields.io/github/stars/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/stargazers)
[![discussions](https://img.shields.io/github/discussions/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/discussions)

[![crates.io](https://img.shields.io/crates/v/catchlight.svg?color=72bffb)](https://crates.io/crates/catchlight)
[![npm](https://img.shields.io/npm/v/%40catchlight%2Fplayer.svg?color=72bffb)](https://www.npmjs.com/package/@catchlight/player)
[![license: MIT / Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue.svg)](#license)

**Turn a single illustration into a living 2.5D character.** Catchlight is an
open-source toolkit for 2.5D character animation. Hand the illustration to your
own AI coding agent and direct it: the agent splits it into layers, rigs them
into animated meshes with hair physics, expressions, and lip sync, and shows you
its work in rounds of review clips you comment on. Characters run in the browser
(WebGPU and WebGL2) or natively in Rust.

<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <picture>
      <source type="image/avif" srcset="assets/live.avif">
      <img src="assets/live.webp" alt="An animated character follows the cursor, smiles when clicked, looks surprised, and speaks with real-time lip sync" width="400">
    </picture>
  </a>
  <br>
  <a href="https://catchlight.hyperlogue.tech/"><strong>Try the demo in your browser →</strong></a>
</p>

## Try it

Every demo runs in your browser without installation.

| Demo | What you can do | Link |
| --- | --- | --- |
| **Interactive character** | Move your cursor to guide the character’s gaze, click or tap for a reaction, and hear the character speak English, Chinese, and Japanese. | [Open the homepage](https://catchlight.hyperlogue.tech/) |
| **Editor** | Replay a real authoring session: an agent presents rounds of review clips while a person comments, picks, and accepts. Pause to take over. | [Open the editor](https://catchlight.hyperlogue.tech/?demo=editor) |
| **Face tracking** | Mirror your head movements, blinks, and shoulder tilt using your webcam. | [Try face tracking](https://catchlight.hyperlogue.tech/?demo=face) |
| **Lip sync** | Sync her mouth to a sample voice, your own audio file, or your microphone. | [Try lip sync](https://catchlight.hyperlogue.tech/?demo=lipsync) |
| **Lighthouse Café** | Shift focus from the sleeping cat to the harbor, move the camera, and download the scene and character models. | [Explore the scene](https://catchlight.hyperlogue.tech/?demo=scene) |

Face tracking and lip sync process camera and microphone input in your browser.

## Highlights

### From a single illustration to a rigged character

Drag an illustration into the Editor, or choose **File › New Character from
Drawing…**. Nano Banana 3 splits the artwork into layers and generates reference
shapes for mouths, closed eyes, and head turns. Catchlight then builds the
meshes, head and body motion, hair physics, blinks, eye catchlights, and 21
lip-sync visemes. You'll see a cost estimate upfront before anything is charged,
and every layer stays editable afterward. Already have layered art, like a
[See-through](https://github.com/shitagaki-lab/see-through) PSD? You can open it
in the same wizard.

Prefer the command line? With your own Gemini API key, the following
commands send two paid image requests to split the drawing and up to three more
to generate the reference art. The result is a standalone `.clm` model.

```sh
catchlight-editor config set-key --gemini
catchlight-editor split drawing.png -o layers/
catchlight-editor rig layers/ -o character.clm --gemini
```

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/hero.avif">
    <img src="assets/hero.webp" alt="Catchlight 2.5D animation: one illustration split into 14 layers, deformed by a 30,529-vertex mesh, with parameter-driven expressions" width="840">
  </picture>
</p>

### A desktop editor for the fine details

The Catchlight Editor runs natively on macOS, Windows, and Linux. Browse the
layer tree, pose parameters and expressions, reshape meshes, record keypoints,
and pin review comments directly to parts of the model.

<p align="center">
  <img src="assets/editor-overview.png" alt="Catchlight Editor showing the Structure tree, character canvas with a mesh overlay, Keypoints dock, and Properties panel" width="840">
</p>

### Lip sync from any voice

`startLipSync` syncs a character's mouth to a microphone, a live call, or an
`<audio>` or `<video>` element—no transcript needed. A 27 KB neural network
predicts mouth shapes directly from audio with ~50 ms latency, and works across
languages.

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/lip-sync.avif">
    <img src="assets/lip-sync.webp" alt="Catchlight audio lip sync showing live vowel activations across English and Chinese" width="540">
  </picture>
</p>

### Built to work with AI coding agents

`catchlight-editor-cli` connects automatically to the running Editor so an agent
can build and edit the character right in front of you. Two bundled skills
teach agents the work: authoring a character from a drawing in rounds of
review clips you comment on (`author-catchlight-character`), and rendering it
into a video (`film-with-catchlight-model`).

```sh
npx skills add hyperlogue/catchlight --skill author-catchlight-character --global
```

### Open source and ready to ship

The software is available under MIT or Apache-2.0. Models and images are
CC0 unless marked otherwise. See the [license](#license) for details.

## Quick start

### Put a character on a web page

```sh
npm install @catchlight/player
```

Serve your model at `/models/character.clm` or update the URL below.

```html
<canvas style="width: 400px; height: 500px"></canvas>
<button type="button" aria-pressed="false">Microphone</button>
```

```ts
import { Player, startLipSync, type LipSync } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

await init();
const canvas = document.querySelector('canvas')!;
const button = document.querySelector('button')!;
const file = await fetch('/models/character.clm');
const player = await Player.create(wasm, canvas, await file.arrayBuffer(), {
  background: 'transparent',
});
player.setBlinking(true);
addEventListener('pointermove', (event) => {
  const box = canvas.getBoundingClientRect();
  player.lookAt(event.clientX - box.left, event.clientY - box.top);
});
let sync: LipSync | undefined;
button.onclick = async () => {
  button.disabled = true;
  try {
    if (sync) {
      sync.stop();
      sync = undefined;
    } else {
      sync = await startLipSync(player);
    }
    button.setAttribute('aria-pressed', String(!!sync));
  } finally {
    button.disabled = false;
  }
};
```

### Get the Editor

[Download the Editor](https://catchlight.hyperlogue.tech/#download) for macOS,
Windows, or Linux, or install it from the terminal:

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS and Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
npm install -g @catchlight/editor @catchlight/editor-cli                                      # macOS/Linux x64 or arm64, Windows x64
```

```sh
catchlight-editor character.clp
```

The Editor autosaves changes to the `.clp` project. A `.clm` model opens
read-only. Choose **Edit a copy** to make changes, then save the copy to a
new `.clp` path. Export a `.clm` for playback.

## What to use

| To do this | Use |
| --- | --- |
| Create or edit characters | The [Catchlight Editor](crates/catchlight-editor/README.md) |
| Create a character from one illustration | **New Character from Drawing…** in the Editor, or `catchlight-editor split` and `rig` |
| Let an AI agent edit the open model | [`catchlight-editor-cli`](crates/catchlight-editor-cli/README.md) |
| Play characters on a web page | [`@catchlight/player`](packages/player/README.md) |
| Embed the editor in a React app | [`@catchlight/editor-web`](packages/editor-web/README.md) |
| Build your own web editor without React | [`@catchlight/editor-core`](packages/editor-core/README.md) |
| Play characters in a Rust app | [`catchlight`](crates/catchlight/README.md), with the `wgpu` feature to draw them |
| Play characters in a Bevy game | [`catchlight`](crates/catchlight/README.md) with the `bevy` feature |
| Rig segmented artwork from Rust | [`catchlight-auto-rig`](crates/catchlight-auto-rig/README.md) |
| Inspect, render or convert `.clm` models and manage `.clp` projects | [`catchlight-cli`](crates/catchlight-cli/README.md) |
| Stream a character to OBS on Linux or macOS | `cargo run -p catchlight-stage` with the [OBS plugin](crates/catchlight-obs/README.md) |
| Control an editor server from Python | The [Python client](python/README.md) |

<details>
<summary><strong>npm packages</strong></summary>

Each library builds on the previous one:

```text
@catchlight/player  <-  @catchlight/editor-core  <-  @catchlight/editor-web
```

- **`@catchlight/player`** loads and plays characters, including lip sync and
  camera framing, with no editing code.
- **`@catchlight/editor-core`** adds editor sessions, backends, and storage. Its
  WASM bundle includes the player runtime. Install `@catchlight/player` as
  a peer dependency and initialize just the editor runtime.
- **`@catchlight/editor-web`** provides the React editor, its default theme, and
  the hooks and unstyled primitives to build your own UI. Install it alongside
  `editor-core`, `player`, `react`, and `react-dom`.
- **`@catchlight/editor`** installs the desktop Editor (not a library). npm
  automatically pulls in the `@catchlight/editor-<os>-<cpu>` binary package for
  your platform—you don't need to install it directly.
- **`@catchlight/editor-cli`** is the command-line client that agents and
  scripts use to edit the model open in the Editor.

Migration note: `@catchlight/core` was split into `@catchlight/editor-core` (for
editing) and `@catchlight/player` (for playback only). `@catchlight/react` and
`@catchlight/editor-ui` are now `@catchlight/editor-web`.

</details>

<details>
<summary><strong>Rust crates</strong></summary>

Most Rust apps only need the top-level `catchlight` crate:

```toml
[dependencies]
catchlight = { version = "0.13", features = ["wgpu"] }
```

Omit `wgpu` if you want to evaluate animations without rendering. For Bevy, use
the `bevy` feature instead (it includes `wgpu`).

| Crates | Purpose |
| --- | --- |
| `catchlight` | The main crate for apps. Re-exports the core and extension crates, plus `wgpu` and `bevy` when enabled. |
| `catchlight-core` | Loads, poses, and animates models. |
| `catchlight-extension-animations`, `-expressions`, `-humanoid` | Animation clips, expressions and lip sync, and standard humanoid controls. |
| `catchlight-wgpu`, `catchlight-bevy` | Rendering with wgpu, and the Bevy plugin. |
| `catchlight-auto-rig` | Turns a segmented layer stack into a rigged project or model. |
| `catchlight-cli` | Offline commands for `.clm` models and `.clp` projects. |
| `catchlight-project`, `-sqlite` | The authoring Project, its storage interface, and the `.clp` file. |
| `catchlight-editor-core`, `-protocol`, `-server`, `-cli` | Editing engine, wire protocol, server, and CLI for building custom editor tooling. |

</details>

## Community

- **Show off your character.** Share what you've made in
  [Show and tell](https://github.com/hyperlogue/catchlight/discussions/categories/show-and-tell)—we
  love featuring community characters here in the README.
- **Questions and ideas.** Ask for help in
  [Q&A](https://github.com/hyperlogue/catchlight/discussions/categories/q-a) or
  share suggestions in
  [Ideas](https://github.com/hyperlogue/catchlight/discussions/categories/ideas).
- **Found a bug?** Open an issue in
  [Issues](https://github.com/hyperlogue/catchlight/issues).

## Acknowledgement

Catchlight is heavily inspired by
[inochi2d](https://github.com/Inochi2D/inochi2d) and
[inox2d](https://github.com/Inochi2D/inox2d). It started as an effort to render
inochi2d models on WebGPU and has since grown its own model format and
semantics. The `catchlight-importer` crate can convert both inochi2d and
LivLiv models.

See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for attribution and
upstream licenses.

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
