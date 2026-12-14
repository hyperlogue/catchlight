# catchlight-editor-cli

The command-line client AI agents and scripts drive a running Catchlight
editor with. It finds the Catchlight Editor app running on this machine
through the connection file the app records, or a server named with
`--server URL --token T` (or `CATCHLIGHT_EDITOR_URL` and
`CATCHLIGHT_EDITOR_TOKEN`). `catchlight-cli` is the separate tool for model
files and offline rendering.

```sh
cargo install catchlight-editor-cli   # or: npm install -g @catchlight/editor-cli
catchlight-editor-cli guide           # how to work in the editor; agents read it first
catchlight-editor-cli session list
catchlight-editor-cli node tree
catchlight-editor-cli help
```

Open a `.clp` project with `session open <path>` to edit it. For a
read-only `.clm`, use `session fork` and then `save <new-path.clp>`.
Use `export <path.clm>` for playback. `request` sends any protocol command
as JSON.

Licensed under MIT OR Apache-2.0.
