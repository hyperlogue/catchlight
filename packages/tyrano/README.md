# Catchlight for TyranoBuilder

A WebGL 2 character plugin for TyranoScript 6.03b. The preview supports
textured parts and masks. Composite nodes are unsupported. Talking animates
the model's `mouth_open` control without audio analysis.

Build from the repository root with `cargo xtask build-wasm` and `bun install`,
then run `bun run build` in `packages/tyrano`. In TyranoBuilder, choose
**Project → Plugins → Add Plugin** and select `dist/catchlight.tbp`.
For TyranoScript, extract `dist/catchlight.zip` into `data/others/plugin/`.

Copy `assets/characters/lan-hero.clm` into the game's `data/others/`.
In Builder, add **Show character** with model `lan-hero.clm` and clip `idle`,
then **Set expression** with `happy`. Use the same character ID for both.
[The sample scene](examples/first.ks) shows the corresponding tags.

Run `bun run demo` to play the scene or `bun run e2e` to test it in Chromium.
Both use the official TyranoScript 6.03b archive, downloaded on first run
or supplied locally via `TYRANO_ZIP`.
