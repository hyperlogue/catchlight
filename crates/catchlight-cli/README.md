# catchlight-cli

Command-line tools for `.clm` model files: inspect, patch, replace textures,
extract or merge addons, compare models, and render images. `project`
creates and checks `.clp` projects, reclaims unused blobs and exports
individual models as `.clm` files. File editing preserves encoded texture
bytes without decoding them.

This tool operates on model files directly; use `catchlight-editor-cli` to
control a running editor session.

```sh
cargo install catchlight-cli
catchlight-cli --help
```

Inspect one model’s controls, selections, revision and manual edit conflicts
with `catchlight-cli project tuning actor.clp --model m1`. Add
`--definition mouth-lead` to include that control’s targets and samples. To change a
selection, save an update like this in `update.json`, using the reported
revision and an available option.

```json
{"if_revision": 3, "selections": {"hair-swing": {"choice": "calmer"}}}
```

Run `catchlight-cli project tuning actor.clp --model m1 --update update.json --preview`.
Omit `--preview` to commit. A null selection resets one control. Omitted
controls keep their selections. Use `{"slider": 0.5}` or `{"grid": [0.2, 0.7]}`
for continuous controls. An update can also include `edits` as property and
sample pairs, `detach` as control IDs, `definitions` as new or replacement
controls and `keep_offsets` as IDs whose numeric edits should follow the
control. These run in that order before selections, in one project save.

[API documentation](https://docs.rs/catchlight-cli) ·
[Project and demos](https://github.com/hyperlogue/catchlight#readme)

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), and [third-party notices](THIRD-PARTY-NOTICES.md).
