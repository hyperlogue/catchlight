<p align="center">
  <img src="assets/title.jpg" alt="Catchlight — 2.5D character animation, featuring Lan" width="960">
</p>

# Catchlight

[![crates.io](https://img.shields.io/crates/v/catchlight.svg?color=72bffb)](https://crates.io/crates/catchlight)
[![npm](https://img.shields.io/npm/v/%40catchlight%2Fplayer.svg?color=72bffb)](https://www.npmjs.com/package/@catchlight/player)

Catchlight is a software stack for 2.5D character animation. It simulates
3D movement through deforming 2D parts.

## Quick start

With Node.js 18 or newer, run the Catchlight Editor, a desktop app:

```sh
npx @catchlight/editor                 # start the editor
npx @catchlight/editor character.clm   # or open a model
```

To try it without installing anything, use the
[browser demo](https://hyperlogue.github.io/catchlight/).

To install the `catchlight-editor` app and the `catchlight-editor-cli` agents'
client as commands instead, use one of:

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS and Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
npm install -g @catchlight/editor @catchlight/editor-cli
```

Coding agents can work in the open editor with you, through
`catchlight-editor-cli`: an agent can run `catchlight-editor-cli node tree`, for
example, or `npx @catchlight/editor-cli node tree` without installing it. Give
your agent the skill:

```sh
npx skills add hyperlogue/catchlight --skill edit-catchlight-model --global
```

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
| Drive the running editor from an agent or a script | [`catchlight-editor-cli`](crates/catchlight-editor-cli/README.md) |
| Control an editor server from Python | the [Python client](python/README.md) |

### npm packages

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
- **`@catchlight/editor`** is the ready-to-run editor app, and
  **`@catchlight/editor-cli`** the client agents drive it with; neither is a
  library. npm also installs the `@catchlight/editor-<os>-<cpu>` or
  `@catchlight/editor-cli-<os>-<cpu>` package for your platform; don't install
  those yourself.

`@catchlight/core` is now `editor-core` for editing, or `player` for playback
only. `@catchlight/react` and `@catchlight/editor-ui` are now `editor-web`.

### Rust crates

Most Rust apps only need `catchlight`:

```toml
[dependencies]
catchlight = { version = "0.5", features = ["wgpu"] }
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
| `catchlight-editor` | The editor app, the same program that `npx @catchlight/editor` runs. It ships as release binaries and on npm, not on crates.io. |
| `catchlight-editor-core`, `-protocol`, `-server`, `-cli` | Editing tools, message types, the editor server and its command-line client, for building your own editor tools. |

## Browser demos

The landing page offers an editor demo (`?demo=editor`) and a face-tracking
demo (`?demo=face`). Both preload Lan from `tests/models/lan.clm`. Face tracking
also follows shoulder posture. It starts only after clicking **Start camera**,
processes frames locally, and downloads MediaPipe assets from Google and
jsDelivr. It requires HTTPS (or
localhost) and camera permission; stopping or leaving the tab releases the
camera. Tracking poses an ephemeral model without saving changes.
Fetch Git LFS objects before building. The empty-state starter action reopens
the same model. `CATCHLIGHT_LOCAL_MODEL` can override it for loopback development
only; production always bundles the repository model.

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

All `.clm` model files and image assets, including PNG (`.png`) and JPEG
(`.jpg`, `.jpeg`) files, are dedicated to the public domain under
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
