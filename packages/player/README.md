# Catchlight browser player

Loads and plays Catchlight characters on the web, drawn with WebGPU or WebGL2.
It has no editor; for that, use `@catchlight/editor-web`.

```sh
npm install @catchlight/player
```

For deployments that require WebGPU, install `@catchlight/player-webgpu` and
use that package name in both imports below. It ships a smaller Wasm module
and the same player API. The default `@catchlight/player` falls back to WebGL2.

```ts
import { Player, startLipSync } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

await init();
const file = await fetch('/character.clm');
const player = await Player.create(wasm, canvas, await file.arrayBuffer(), {
  background: [1, 1, 1],
});
player.play(player.clips()[0]);
player.frame('head');
button.onclick = () => startLipSync(player); // the microphone
```

Give the canvas a CSS size; the player matches its resolution to the screen.
The background is an opaque color, or `'transparent'` to show the page behind
the character. `await player.hitTester()` gives a `hit(x, y)` that tells a
pointer on the character from one beside it, and a `touch(x, y)` that names
the parts under a press and their zones, such as the head. `express('happy')`
eases an expression in, `lookAt(x, y)` turns the eyes and head to the pointer,
and `setBlinking(true)` makes the eyes blink. `Player.snapshot` draws a
thumbnail with no canvas on the page. Call `player.dispose()` when the canvas
goes away.

Importing the package root does not load the WASM runtime. `init` loads the
adjacent `catchlight_bg.wasm`, which bundlers such as Vite emit with the
JavaScript. Serve it as `application/wasm`. To host it yourself, pass
`{ module_or_path: url }` to `init`; the file is exported as
`@catchlight/player/wasm/catchlight_bg.wasm`.

[Project and demo](https://github.com/hyperlogue/catchlight#readme).
Licensed under MIT OR Apache-2.0; license texts and third-party notices are
included in the published package.
