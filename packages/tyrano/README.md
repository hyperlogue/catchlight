# Catchlight for TyranoBuilder

A WebGL 2 character plugin for TyranoScript 6.03b on the web. It draws
textured parts, masks and nested composites. After a WebGL context is
restored, it rebuilds the portrait from the loaded model.

Build from the repository root with `cargo xtask build-wasm` and `bun install`,
then run `bun run build` in `packages/tyrano`. Extract `dist/catchlight.zip`
into the game's `data/others/plugin/`. In TyranoBuilder, choose
**Project → Plugins → Add Plugin** and select `dist/catchlight.tbp`.

For the smaller model, run `cargo xtask tyrano-model` and copy
`packages/tyrano/dist/lan-hero.clm` into the game's `data/others/`.
In Builder, add **Show character** with model `lan-hero.clm` and clip `idle*`
to cycle through her idle animations. Add **Look toward** with `pointer`
and **Talking / idle** with the same character ID. Set the voice buffer to
match **Play Sound Effect** or the character's `voconfig`. Catchlight follows
the Web Audio voice. For silent lines or HTML5 audio, the mouth follows
the text as it appears. Mandarin mouth shapes use approximate pinyin
readings when Chinese collation is available. See [the sample scene](examples/first.ks).

Run `bun run demo` and click through the opening line to hear Lan and her
echo. This also builds `dist/lan-hero.zip` and `dist/tyrano-assets.zip`.
The latter includes the plugin, model, voices and scene for a fresh 6.03b
sample game with `room.jpg`. It replaces the sample's `first.ks`.
Enable Brotli or gzip for `.wasm` files when hosting the game; `.clm` files
are already compressed.

`bun run e2e` tests playback and context recovery in Chromium.
`bun run compare` checks the compact model and composite fixtures against
the standalone player. Fetch the Git LFS models first. Both tests use
FFmpeg and download TyranoScript unless supplied via `TYRANO_ZIP`.
