# @catchlight/player

Loads and plays Catchlight characters on the web, drawn with WebGPU or WebGL2.
It has no editor; for that, use `@catchlight/editor-web`.

```sh
npm install @catchlight/player
```

```html
<canvas style="width: 400px; height: 500px"></canvas>
<button type="button" aria-pressed="false">Microphone</button>
```

```ts
import { Player, startLipSync, type LipSync } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

await init();
const canvas = document.querySelector('canvas')!;
const button = document.querySelector('button')!;
const file = fetch('/character.clm').then((response) => response.arrayBuffer());
const player = await Player.create(wasm, canvas, file, {
  background: [1, 1, 1],
});
const [clip] = player.clips();
if (clip) player.play(clip);
player.frame('head', { transition: { duration: 1.2, easing: 'ease_in_out' } });
let sync: LipSync | undefined;
button.onclick = async () => {
  button.disabled = true;
  try {
    if (sync) {
      sync.stop();
      sync = undefined;
    } else {
      sync = await startLipSync(player);
    }
    button.setAttribute('aria-pressed', String(!!sync));
  } finally {
    button.disabled = false;
  }
};
```

Serve the model at `/character.clm` and run the script after the HTML loads.
The button toggles the microphone. Call `sync?.stop()` before disposing of
the player to release an active microphone. The player matches the canvas
resolution to the screen.
The background is an opaque color, or `'transparent'` to show the page behind
the character. `await player.hitTester()` gives a `hit(x, y)` that tells a
pointer on the character from one beside it, and a `touch(x, y)` that names
the parts under a press and their zones, such as the head. `express('happy')`
eases an expression in, `lookAt(x, y)` turns the eyes and head to the pointer,
and `setBlinking(true)` makes the eyes blink. `Player.snapshot` draws a
thumbnail with no canvas on the page. Call `player.dispose()` when the canvas
goes away.

Importing the package root does not load the WASM runtime. `init` loads one of
two adjacent files, which bundlers such as Vite emit with the JavaScript: a
faster one built with SIMD, or a plain one that older browsers run too, such as
Safari before 18.2. Serve both as `application/wasm`. To host a file yourself,
pass `{ module_or_path: url }` to `init`. They are exported as
`@catchlight/player/wasm/catchlight_simd_bg.wasm` and
`@catchlight/player/wasm/catchlight_bg.wasm`.

Up to four workers help to decode the textures of a large model. They are
started from `blob:` URLs, which a page with a content security policy has to
allow in `worker-src`. Where it does not, the model takes longer to appear.

[Project and demo](https://github.com/hyperlogue/catchlight#readme).
Licensed under MIT OR Apache-2.0; license texts and third-party notices are
included in the published package.
