# Catchlight for TyranoBuilder

A WebGL 2 character plugin for TyranoScript 6.03b. It draws textured parts
and masks on character layers. Composite nodes are unsupported.

Build from the repository root with `cargo xtask build-wasm` and `bun install`,
then run `bun run build` in `packages/tyrano`. In TyranoBuilder, choose
**Project → Plugins → Add Plugin** and select `dist/catchlight.tbp`.
For TyranoScript, extract `dist/catchlight.zip` into `data/others/plugin/`.

Copy `assets/characters/lan-hero.clm` into the game's `data/others/`.
In Builder, add **Show character** with model `lan-hero.clm` and clip `idle*`
to cycle through her idle animations. Add **Look toward** with `pointer`
and **Talking / idle** with the same character ID. Set the voice buffer to
match **Play Sound Effect** or the character's `voconfig`. Catchlight follows
the Web Audio voice. For silent lines or HTML5 audio, the mouth follows
the text as it appears. See [the sample scene](examples/first.ks).

Run `bun run demo` and click through the opening line to hear Lan and her
echo. After building, `bun run e2e` tests the scene in Chromium and
`bun run compare` checks speech poses against the standalone player.
These commands use FFmpeg for the three voice clips and download the
official TyranoScript archive on first run unless supplied via `TYRANO_ZIP`.
