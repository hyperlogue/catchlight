# catchlight-cli

Command-line tools for `.clm` model files: inspect, migrate, extract or
merge addons, compare models, and render images. `project` creates and
checks `.clp` projects, reclaims unused blobs and exports individual models
as `.clm` files. File operations preserve encoded texture bytes without
decoding them.

This tool reads and converts model files; changes to a character go through
the editor with `catchlight-editor-cli`.

```sh
cargo install catchlight-cli
catchlight-cli --help
```

Inspect one model’s controls, selections, revision and manual edit conflicts
with `catchlight-cli project tuning actor.clp --model m1`. Add
`--definition mouth-lead` to include that control’s targets and samples.
Tuning is changed with `catchlight-editor-cli tuning`.

[API documentation](https://docs.rs/catchlight-cli) ·
[Project and demos](https://github.com/hyperlogue/catchlight#readme)

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), and [third-party notices](THIRD-PARTY-NOTICES.md).
