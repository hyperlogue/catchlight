<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <img src="assets/title.jpg" alt="Catchlight: 2.5D character animation, featuring Lan" width="960">
  </a>
</p>

<p align="center">
  <strong>English</strong> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.ja.md">日本語</a>
</p>

# Catchlight

[![live demo](https://img.shields.io/badge/live%20demo-meet%20Lan-1c6db5?style=for-the-badge)](https://catchlight.hyperlogue.tech/)
[![stars](https://img.shields.io/github/stars/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/stargazers)
[![discussions](https://img.shields.io/github/discussions/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/discussions)

[![crates.io](https://img.shields.io/crates/v/catchlight.svg?color=72bffb)](https://crates.io/crates/catchlight)
[![npm](https://img.shields.io/npm/v/%40catchlight%2Fplayer.svg?color=72bffb)](https://www.npmjs.com/package/@catchlight/player)
[![license: MIT / Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue.svg)](#license)

**One drawing in, a living character out.** Catchlight is an open-source
stack for 2.5D character animation. It splits an illustration into layers,
rigs them into deforming meshes with hair physics, expressions and lip sync,
and plays the character on WebGPU, WebGL2 and native Rust.

<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <picture>
      <source type="image/avif" srcset="assets/live.avif">
      <img src="assets/live.webp" alt="Lan on the Catchlight homepage: she follows the pointer, smiles at a tap, looks surprised, then speaks with lip sync" width="400">
    </picture>
  </a>
  <br>
  <a href="https://catchlight.hyperlogue.tech/"><strong>Meet Lan live in your browser →</strong></a>
</p>

## Try it

Nothing to install. Each demo loads Lan, the example character:

| Demo | What it does | Link |
| --- | --- | --- |
| **Meet Lan** | She follows your pointer, reacts to a tap, and speaks English, Chinese and Japanese. | [Open the homepage](https://catchlight.hyperlogue.tech/) |
| **Editor** | Inspect Lan's layers, meshes and parameters, and pose her. | [Open the editor](https://catchlight.hyperlogue.tech/?demo=editor) |
| **Face tracking** | She follows your head, blinks and shoulders through your camera. | [Try face tracking](https://catchlight.hyperlogue.tech/?demo=face) |
| **Lip sync** | Drive her mouth from a sample voice, your own file, or your microphone. | [Try lip sync](https://catchlight.hyperlogue.tech/?demo=lipsync) |

Camera frames and audio stay in your browser.

## Highlights

### A character from one drawing

Drop a drawing on the Editor, or choose **File › New Character from
Drawing…**. Nano Banana 3 splits it into layers and draws the mouth shapes,
closed eyes and head turns; Catchlight then builds the meshes, head and body
turns, hair motion, blinks, eye catchlights and 21 lip-sync visemes. You see a
rough price before anything is paid for, and every layer stays editable
afterwards. Layered art you already have, such as a
[See-through](https://github.com/shitagaki-lab/see-through) PSD, opens in the
same wizard.

The same steps run from a terminal, with your own Gemini key:

```sh
catchlight-editor split drawing.png -o layers/
catchlight-editor rig layers/ -o character.clm --gemini
```

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/hero.avif">
    <img src="assets/hero.webp" alt="Catchlight 2.5D animation: one illustration split into 14 layers, deformed by a 30,529-vertex mesh, with parameter-driven expressions" width="840">
  </picture>
</p>

### An editor for the details

The Catchlight Editor is a desktop app for macOS, Windows and Linux. Browse
the layer tree, pose parameters and expressions, reshape meshes, record
keypoints, and pin review threads to parts of the model.

<p align="center">
  <img src="assets/editor-overview.png" alt="Catchlight Editor showing the Structure tree, character canvas with a mesh overlay, Keypoints dock, and Properties panel" width="840">
</p>

### Lip sync from any voice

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

### Built for coding agents

`catchlight-editor-cli` finds the running Editor, so an agent edits the model
you are looking at. Three skills teach an agent the work: editing a model
(`edit-catchlight-model`), building one from a single drawing
(`catchlight-model-from-illustration`), and filming one into a video
(`film-with-catchlight-model`).

```sh
npx skills add hyperlogue/catchlight --skill edit-catchlight-model --global
```

### Yours to ship

The software is MIT or Apache-2.0. Lan and every bundled image are CC0: use
her in your product, your stream or your game without asking.

## Quick start

### Put a character on a web page

```sh
npm install @catchlight/player
```

```ts
import { Player, startLipSync } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

await init();
const file = await fetch('https://catchlight.hyperlogue.tech/models/lan.clm');
const player = await Player.create(wasm, canvas, await file.arrayBuffer(), {
  background: 'transparent',
});
player.setBlinking(true);
addEventListener('pointermove', (event) => {
  const box = canvas.getBoundingClientRect();
  player.lookAt(event.clientX - box.left, event.clientY - box.top);
});
button.onclick = () => startLipSync(player); // the microphone
```

### Get the Editor

[Download it](https://catchlight.hyperlogue.tech/#download) for macOS, Windows
or Linux, or install it from a terminal:

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS and Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
npm install -g @catchlight/editor @catchlight/editor-cli                                      # any of them
```

```sh
catchlight-editor character.clm
```

## What to use

| To do this | Use |
| --- | --- |
| Create or edit characters | The [Catchlight Editor](crates/catchlight-editor/README.md) |
| Make a character from one drawing | **New Character from Drawing…** in the Editor, or `catchlight-editor split` and `rig` |
| Let an agent edit the open model | [`catchlight-editor-cli`](crates/catchlight-editor-cli/README.md) |
| Play characters on a web page | [`@catchlight/player`](packages/player/README.md) |
| Put the editor in a React app | [`@catchlight/editor-web`](packages/editor-web/README.md) |
| Build your own web editor without React | [`@catchlight/editor-core`](packages/editor-core/README.md) |
| Play characters in a Rust app | [`catchlight`](crates/catchlight/README.md), with the `wgpu` feature to draw them |
| Play characters in a Bevy game | [`catchlight`](crates/catchlight/README.md) with the `bevy` feature |
| Rig See-through layers from Rust | [`catchlight-auto-rig`](crates/catchlight-auto-rig/README.md) |
| Inspect, change or render `.clm` files from scripts | [`catchlight-cli`](crates/catchlight-cli/README.md) |
| Control an editor server from Python | the [Python client](python/README.md) |

<details>
<summary><strong>npm packages</strong></summary>

Each library builds on the one before it:

```text
@catchlight/player  <-  @catchlight/editor-core  <-  @catchlight/editor-web
```

- **`@catchlight/player`** loads and plays characters, with lip sync and camera
  framing. It has no editing code.
- **`@catchlight/editor-core`** adds editor sessions, backends and storage. Its
  WASM module includes the player's, so load only this one when editing.
- **`@catchlight/editor-web`** adds the React editor, its default theme, and the
  hooks and unstyled parts to build your own. Install it with `editor-core`,
  `player`, `react` and `react-dom`.
- **`@catchlight/editor`** is the desktop Editor, not a library. npm also
  installs the `@catchlight/editor-<os>-<cpu>` package for your platform; don't
  install those yourself.
- **`@catchlight/editor-cli`** is the command-line client agents and scripts
  use to edit the model open in the Editor.

`@catchlight/core` is now `editor-core` for editing, or `player` for playback
only. `@catchlight/react` and `@catchlight/editor-ui` are now `editor-web`.

</details>

<details>
<summary><strong>Rust crates</strong></summary>

Most Rust apps only need `catchlight`:

```toml
[dependencies]
catchlight = { version = "0.11", features = ["wgpu"] }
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
| `catchlight-editor-core`, `-protocol`, `-server`, `-cli` | Editing tools, message types, the editor server and its command-line client, for building your own editor tools. |

</details>

## Community

- **Show what you made.** Post your character in
  [Show and tell](https://github.com/hyperlogue/catchlight/discussions/categories/show-and-tell);
  we feature community characters in this README.
- **Ask and propose.** Questions go to
  [Q&A](https://github.com/hyperlogue/catchlight/discussions/categories/q-a),
  ideas to [Ideas](https://github.com/hyperlogue/catchlight/discussions/categories/ideas).
- **Report a bug** in [Issues](https://github.com/hyperlogue/catchlight/issues).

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
