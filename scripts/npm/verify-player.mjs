import { copyFileSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { execFileSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

// The same Linux/Mesa flags as apps/site/e2e/drive.ts.
const BASE = ['--no-sandbox', '--no-first-run', '--disable-dev-shm-usage', '--use-angle=vulkan', '--ignore-gpu-blocklist'];
const TIERS = {
  webgpu: [...BASE, '--ozone-platform=x11', '--enable-skia-graphite',
    '--skia-graphite-dawn-backend=vulkan', '--enable-unsafe-webgpu'],
  // Without WebAssembly SIMD as well, since a browser that old has no WebGPU either.
  webgl2: [...BASE, '--headless=new', '--enable-features=Vulkan', '--use-vulkan=native',
    '--disable-features=WebGPUService', '--js-flags=--no-enable-sse4-1 --no-enable-ssse3'],
};
const WASM = { webgpu: 'player_simd_bg', webgl2: 'player_bg' };

const PAGE = `
import { Player, READBACK, ScenePlayer, encodeImage } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

const sleep = ms => new Promise(done => setTimeout(done, ms));

// Chromium can drop the contexts of its first second while its GPU process starts.
async function graphicsReady() {
  for (let tries = 0; tries < 20; tries++) {
    await navigator.gpu?.requestAdapter();
    const gl = document.createElement('canvas').getContext('webgl2');
    await sleep(1500);
    if (gl && !gl.isContextLost()) return;
  }
  throw new Error('no graphics context outlived the browser starting');
}

window.start = async () => {
  await graphicsReady();
  await init();
  const canvas = document.querySelector('canvas');
  const clm = await (await fetch('/lan.clm')).arrayBuffer();
  const unreadable = await Player.create(wasm, canvas, clm.slice(0, 1000)).then(() => '', String);
  // The textures loaded before the first frame, and those that workers decoded.
  const loaded = [0, 0];
  const { loadTexture } = wasm.Player.prototype;
  wasm.Player.prototype.loadTexture = function (gpu, index, prepared) {
    if (prepared) loaded[1]++;
    loadTexture.call(this, gpu, index, prepared);
    loaded[0]++;
  };
  // Configuring a canvas clears it.
  let before;
  const context = window.GPUCanvasContext?.prototype;
  if (context) {
    const { configure } = context;
    context.configure = function (...options) {
      if (this.canvas === canvas) before ??= loaded[0];
      configure.apply(this, options);
    };
  }
  const player = await Player.create(wasm, canvas, Promise.resolve(clm), { background: [1, 0, 0] });
  player.setMotionPaused(true);
  await sleep(1000);
  // A readback advances nothing, so a pose shows only after a frame.
  const picture = async (target = canvas) => {
    for (let i = 0; i < 2; i++) await new Promise(requestAnimationFrame);
    return (await target[READBACK]()).rgba;
  };
  const rest = await picture();
  const changed = (a, b) => {
    let pixels = 0;
    for (let i = 0; i < a.length; i += 4) {
      if (Math.abs(a[i] - b[i]) + Math.abs(a[i + 1] - b[i + 1]) + Math.abs(a[i + 2] - b[i + 2]) > 30) pixels++;
    }
    return pixels;
  };
  const red = new Uint8Array(rest.length).map((_, i) => (i % 4 === 0 || i % 4 === 3 ? 255 : 0));
  const result = {
    unreadable,
    loaded: [...loaded, player.modelStats().textures],
    before,
    still: changed(rest, await picture()),
    tier: canvas.getContext('webgl2') ? 'webgl2' : 'webgpu',
    corner: [...rest.slice(0, 4)],
    drawn: changed(rest, red),
    pixels: rest.length / 4,
    bounds: player.bounds(),
    posed: 0,
  };
  for (const param of player.params()) {
    player.setParam(param.id, param.max);
    result.posed = Math.max(result.posed, changed(rest, await picture()));
    player.setParam(param.id, param.default);
  }

  // Each eases the face away from rest and back to it.
  const moved = async () => changed(rest, await picture());
  result.expressed = [player.express('no such expression'), player.express('happy', { fade: 0.1 })];
  await sleep(500);
  result.expressed.push(await moved());
  player.express(undefined, { fade: 0.1 });
  await sleep(500);
  result.expressed.push(await moved());

  player.lookAt(canvas.clientWidth * 2, 0);
  await sleep(2500);
  result.looked = [await moved()];
  player.lookAt();
  await sleep(2500);
  result.looked.push(await moved());

  player.setBlinking(true);
  result.blinked = [0];
  // Playback caps a frame at 100 ms. On a busy renderer, seven wall
  // seconds can end before the first blink, or two frames can span it.
  let previous = await new Promise(requestAnimationFrame);
  for (let elapsed = 0; elapsed < 7000 && result.blinked[0] <= 20;) {
    const now = await new Promise(requestAnimationFrame);
    elapsed += Math.min(now - previous, 100);
    previous = now;
    const frame = await canvas[READBACK]();
    result.blinked[0] = Math.max(result.blinked[0], changed(rest, frame.rgba));
  }
  player.setBlinking(false);
  await sleep(200);
  result.blinked.push(await moved());

  // A thumbnail, made while the page's own player goes on drawing.
  const shot = await Player.snapshot(wasm, clm, { width: 64, height: 96, zone: 'head' });
  let opaque = 0;
  for (let i = 3; i < shot.data.length; i += 4) if (shot.data[i] === 255) opaque++;
  const png = await encodeImage(shot);
  result.snapshot = { size: [shot.width, shot.height], corner: shot.data[3], opaque, png: [png.type, png.size > 100] };
  result.after = await moved();

  result.framed = player.frame('full_body');
  result.unmarked = player.frame('no such zone');

  // Transparent: the page shows in a corner, and a pointer can tell the model from it.
  player.setBackground('transparent');
  let image;
  let solid;
  // Now and then Mesa's software renderer, which CI draws with, gives an empty picture.
  for (let tries = 0; tries < 5; tries++) {
    await picture();
    image = await player.capture();
    solid = 0;
    while (solid < image.data.length && image.data[solid + 3] !== 255) solid += 4;
    if (solid < image.data.length) break;
  }
  const at = [(solid / 4) % image.width + 0.5, Math.floor(solid / 4 / image.width) + 0.5]
    .map((pixel, axis) => pixel * (axis ? canvas.clientHeight / image.height : canvas.clientWidth / image.width));
  const tester = await player.hitTester();
  result.clear = {
    size: [image.width, image.height, canvas.width, canvas.height],
    corner: [...image.data.slice(0, 4)],
    hits: [tester.hit(1, 1), tester.hit(...at), tester.hit(-1, 1), tester.hit(1, 1, 1000)],
    touches: [tester.touch(1, 1) ?? null, tester.touch(...at) ?? null],
  };
  player.dispose();

  if (result.tier === 'webgl2') {
    // The browser keeps returning the released context for this element.
    result.reuse = await ScenePlayer.create(wasm, canvas).then(scene => scene.dispose(), String);
  }
  const stage = canvas.cloneNode(false);
  canvas.replaceWith(stage);
  const scene = await ScenePlayer.create(wasm, stage);
  await scene.setScene(await (await fetch('/set.clm')).arrayBuffer());
  const lan = scene.loadModel(clm);
  const place = (x) => scene.place(lan, { layer: 'characters', position: [x, 0], height: 1, anchor: 'center' });
  const left = await place(-0.28);
  const right = await place(0.28);
  scene.camera.frame([left.id, right.id], { zone: 'head' });
  left.setVisemeWeight('pp', 1);
  right.setVisemeWeight('pp', 1);
  const closed = await picture(stage);
  left.setVisemeWeight('pp');
  left.setVisemeWeight('ae', 1);
  const open = await picture(stage);
  right.setVisemeWeight('pp');
  right.setVisemeWeight('ae', 1);
  const both = await picture(stage);
  const halves = (a, b) => {
    const counts = [0, 0];
    for (let i = 0; i < a.length; i++) {
      if (a[i] !== b[i]) counts[Number((i >> 2) % stage.width >= stage.width / 2)]++;
    }
    return counts;
  };
  const sceneCamera = scene.camera.current;
  const sigma = 5;
  scene.camera.set({ focus_depth: 1, defocus_strength: sigma * sceneCamera.height / (stage.height * scene.info.layout.reference_height) });
  const gaussian = await picture(stage);
  scene.blurMode = 'disk';
  const disk = await picture(stage);
  scene.blurMode = 'gaussian';
  result.blur = { changed: changed(gaussian, disk), restored: changed(gaussian, await picture(stage)) };
  scene.camera.set(sceneCamera);
  const [first, second] = left.clips();
  left.play(first);
  right.play(second);
  const samples = new Float32Array(2048);
  left.pushVoice(samples, 48000);
  right.pushVoice(samples, 48000, 'formants');
  const together = left.playing()?.name === first && right.playing()?.name === second && left.voice() && right.voice();
  left.stop();
  left.clearVoice();
  result.cast = {
    left: halves(closed, open), right: halves(open, both),
    together: !!together,
    independent: !left.playing() && !left.voice() && right.playing()?.name === second && !!right.voice(),
  };
  scene.dispose();
  return result;
};
`;

export async function playerDraws(root, output, releases) {
  const dir = mkdtempSync(resolve(tmpdir(), 'catchlight-player-'));
  try {
    writeFileSync(resolve(dir, 'package.json'), JSON.stringify({ private: true, type: 'module' }));
    const player = releases.find(p => p.name === '@catchlight/player');
    execFileSync('npm', ['install', '--ignore-scripts', '--no-audit', '--no-fund', resolve(output, player.filename)],
      { cwd: dir, stdio: 'inherit' });
    assert.deepEqual(readdirSync(resolve(dir, 'node_modules')).filter(name => !name.startsWith('.')), ['@catchlight']);
    assert.deepEqual(readdirSync(resolve(dir, 'node_modules/@catchlight')), ['player']);

    const size = file => statSync(resolve(output, file)).size;
    assert(size('player/dist/wasm/player_bg.wasm') < size('editor-core/dist/wasm/catchlight_bg.wasm') * 0.6,
      'The player must stay much smaller than the editor');

    const model = resolve(root, 'assets/characters/lan.clm');
    assert(!readFileSync(model).subarray(0, 40).toString('latin1').startsWith('version https://git-lfs'),
      'Lan is a Git LFS pointer; run `git lfs pull --include=assets/characters/lan.clm`.');
    writeFileSync(resolve(dir, 'index.html'),
      '<!doctype html><link rel="icon" href="data:,"><canvas style="width:400px;height:500px"></canvas><script type="module" src="/page.js"></script>');
    writeFileSync(resolve(dir, 'page.js'), PAGE);

    const require = createRequire(resolve(root, 'apps/site/package.json'));
    const { build, preview } = await import(require.resolve('vite'));
    const { chromium } = require('playwright-core');
    await build({ root: dir, configFile: false, envDir: false, logLevel: 'warn', build: { target: 'es2022' } });
    copyFileSync(model, resolve(dir, 'dist/lan.clm'));
    copyFileSync(resolve(root, 'tests/models/quad_over_bg.clm'), resolve(dir, 'dist/set.clm'));
    assert(existsSync(resolve(dir, 'dist/index.html')));
    const server = await preview({ root: dir, configFile: false, envDir: false, logLevel: 'warn',
      preview: { host: '127.0.0.1', port: 0 } });
    try {
      const executablePath = process.env.CHROMIUM ?? execFileSync('which', ['chromium'], { encoding: 'utf8' }).trim();
      for (const [tier, args] of Object.entries(TIERS)) {
        const browser = await chromium.launch({ executablePath, headless: false, args });
        try {
          const page = await browser.newPage();
          const errors = [];
          const loaded = [];
          page.on('request', request => {
            const file = new URL(request.url()).pathname.split('/').pop();
            if (file.endsWith('.wasm')) loaded.push(file);
          });
          page.on('pageerror', error => errors.push(error.message));
          page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
          await page.goto(server.resolvedUrls.local[0]);
          await page.waitForFunction(() => typeof window.start === 'function');
          // A WASM trap can leave the in-flight promise unsettled.
          const result = await Promise.race([
            new Promise((_, reject) => page.once('pageerror', reject)),
            page.evaluate(() => window.start()),
          ]);
          console.log(`player on ${tier}:`, JSON.stringify(result));
          assert.deepEqual(errors, []);
          assert.equal(result.tier, tier);
          assert(loaded.length === 1 && loaded[0].startsWith(`${WASM[tier]}-`),
            `The loader must fetch ${WASM[tier]} alone, not ${loaded}`);
          assert.match(result.unreadable, /^Error/, 'A file cut short is refused, and its canvas can be used again');
          assert.equal(result.loaded[0], result.loaded[2], 'Every texture is loaded before the first frame');
          assert(result.loaded[1] > 0, 'Workers decode textures of a large model');
          if (tier === 'webgpu') assert.equal(result.before, result.loaded[2], 'The canvas keeps what it shows while textures load');
          if (tier === 'webgl2') assert.match(result.reuse, /^WebGL2 context lost.*fresh canvas/);
          assert(result.cast.left[0] > 0 && !result.cast.left[1], 'Only the left actor opens her mouth');
          assert(!result.cast.right[0] && result.cast.right[1] > 0, 'Only the right actor opens her mouth');
          assert(result.blur.changed > 0 && !result.blur.restored, 'Switching to a disk changes defocus and Gaussian restores it');
          assert(result.cast.together && result.cast.independent, 'Each placement has its own clip and voice');
          assert.deepEqual(result.corner, [255, 0, 0, 255]);
          assert(result.drawn > result.pixels / 20, 'The model must be drawn');
          assert.equal(result.still, 0, 'Nothing else may move the model');
          assert(result.posed > 100, 'A param must move the model');
          assert.equal(result.bounds?.length, 4);
          assert.deepEqual([result.framed, result.unmarked], [true, false]);
          const [unknown, known, shown, cleared] = result.expressed;
          assert.deepEqual([unknown, known], [false, true], 'Only an expression the model has is shown');
          assert(shown > 20 && cleared === 0, 'An expression eases in and out again');
          assert(result.looked[0] > 20 && result.looked[1] === 0, 'The eyes and head turn to a point and back');
          assert(result.blinked[0] > 20 && result.blinked[1] === 0, 'The eyes blink only while asked to');
          const { snapshot } = result;
          assert.deepEqual(snapshot.size, [64, 96], 'A snapshot is the size asked for');
          assert(snapshot.corner === 0 && snapshot.opaque > 64 * 96 / 4, 'A snapshot shows the head over nothing');
          assert.deepEqual(snapshot.png, ['image/png', true], 'A picture is encoded as a PNG');
          assert.equal(result.after, 0, 'A snapshot leaves the page\'s own player as it was');
          const { clear } = result;
          assert.deepEqual(clear.size.slice(0, 2), clear.size.slice(2), 'A capture is the canvas in device pixels');
          assert.deepEqual(clear.corner, [0, 0, 0, 0], 'A transparent background leaves the corner clear');
          assert.deepEqual(clear.hits, [false, true, false, true], 'A hit test tells the model from the page around it');
          const [beside, on] = clear.touches;
          assert.equal(beside, null, 'A touch beside the model finds nothing');
          assert(on?.parts.length > 0 && on.parts.every(part => part.id && Array.isArray(part.zones)),
            'A touch on the model names the parts there and their zones');
        } finally {
          await browser.close();
        }
      }
    } finally {
      await new Promise((done, reject) => server.httpServer.close(error => error ? reject(error) : done()));
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
