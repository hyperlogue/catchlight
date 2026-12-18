# catchlight-editor

The Catchlight Editor: a desktop app for rigging and animating 2.5D
characters. Local AI agents drive the open session with
[`catchlight-editor-cli`](../catchlight-editor-cli/README.md) while you watch.

Install it with the release script (macOS and Linux; on Windows run
`irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex`),
which installs `catchlight-editor-cli` beside it, or with npm:

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh
npm install -g @catchlight/editor @catchlight/editor-cli
```

```sh
catchlight-editor character.clp
```

Projects autosave as you edit. A `.clm` model opens read-only. Choose
**Edit a copy** to make changes and save to a new `.clp` project. Export
a `.clm` for playback.

`catchlight-editor split`, `rig` and `config` work without a window; see
`catchlight-editor --help`.

The Editor asks before downloading the 39 MB face landmark model from
Hugging Face to fit a head graph. For unattended rigging, set
`CATCHLIGHT_HRNETV2` to a local copy or use the model cached after
a confirmed download.

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), and [third-party notices](THIRD-PARTY-NOTICES.md).
