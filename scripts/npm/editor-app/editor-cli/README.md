# @catchlight/editor-cli

The command-line client AI agents and scripts drive a running
[Catchlight Editor](https://www.npmjs.com/package/@catchlight/editor) with.
It finds the Editor running on this machine; `--server <url> --token <token>`
names another one.

```sh
npx @catchlight/editor-cli guide          # how to work in the editor; agents read it first
npx @catchlight/editor-cli session list
npx @catchlight/editor-cli node tree
```

Install it globally (`npm install -g @catchlight/editor-cli`) to get a
`catchlight-editor-cli` command. npm installs only the build for your platform
(Linux x64/arm64, macOS arm64/x64, Windows x64); the same binaries are on the
[GitHub releases](https://github.com/hyperlogue/catchlight/releases) and on
crates.io as `catchlight-editor-cli`.

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), and [third-party notices](THIRD-PARTY-NOTICES.md).
