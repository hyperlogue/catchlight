import { Player } from "@catchlight/player";
import init, { MeshPlayer } from "@catchlight/wasm/mesh.js";
import { renderer } from "../src/renderer";

// Only this test page loads the standalone renderer. The game ships mesh WASM.
export async function compare(fixtures: string[]) {
  const glue = "/player_bg.js";
  const wasm = await import(glue);
  const { instance } = await WebAssembly.instantiateStreaming(fetch("/player_bg.wasm"), { "./player_bg.js": wasm });
  wasm.__wbg_set_wasm(instance.exports);
  (instance.exports.__wbindgen_start as () => void)();

  const { memory } = await init({ module_or_path: "/data/others/plugin/catchlight/mesh_bg.wasm" });
  const model = new Uint8Array(await (await fetch("/data/others/lan-hero.clm")).arrayBuffer());
  const canvas = () => {
    const c = document.createElement("canvas");
    c.width = 600;
    c.height = 900;
    return c;
  };
  const standalone = canvas();
  document.body.append(standalone);
  const original = await (await fetch("/original.clm")).arrayBuffer();
  const player = await Player.create(wasm, standalone, original, { background: "transparent" });
  player.frame(undefined, { padding: 0.03 });
  player.pause();
  const portrait = canvas();
  const gl = portrait.getContext("webgl2", { antialias: false, depth: false, preserveDrawingBuffer: true })!;
  const mesh = new MeshPlayer(model, gl.getParameter(gl.MAX_TEXTURE_SIZE));
  const view = renderer(gl, mesh, memory);
  const image = canvas().getContext("2d")!;
  const clip = await (await fetch("/data/sound/en.mp3")).arrayBuffer();
  const voice = await new OfflineAudioContext(1, 1, 24000).decodeAudioData(clip);
  const errors: { shape: string; frame: number; mouth?: number }[] = [];
  async function compareFrame(shape: string, reference: Player, actualCanvas: HTMLCanvasElement) {
    const expected = await reference.capture();
    if (expected.width !== actualCanvas.width || expected.height !== actualCanvas.height) throw Error("Different camera sizes");
    image.clearRect(0, 0, actualCanvas.width, actualCanvas.height);
    image.drawImage(actualCanvas, 0, 0);
    const actual = image.getImageData(0, 0, actualCanvas.width, actualCanvas.height);
    // Straight RGB is undefined at zero alpha. Compare both on a dark background.
    let sum = 0, mouth = 0;
    for (let i = 0; i < actual.data.length; i += 4) {
      const x = i / 4 % actualCanvas.width, y = Math.floor(i / 4 / actualCanvas.width);
      for (let channel = 0; channel < 4; channel++) {
        const value = (data: Uint8ClampedArray) => data[i + 3]! * (channel === 3 ? 1 : data[i + channel]! / 255);
        const diff = Math.abs(value(actual.data) - value(expected.data));
        sum += diff;
        if (x >= 240 && x < 350 && y >= 323 && y < 383) mouth += diff;
      }
    }
    const frame = sum / actual.data.length;
    errors.push(fixtures.includes(shape) ? { shape, frame } : { shape, frame, mouth: mouth / (110 * 60 * 4) });
  }
  for (const shape of ["pp", "ow", "iy", "voice"]) {
    if (shape === "voice") {
      const samples = voice.getChannelData(0).subarray(0, 7200);
      player.pushVoice(samples, voice.sampleRate);
      mesh.pushVoice(samples, voice.sampleRate);
      // Voice applies on the next tick. Pose both players at the same instant.
      player.express("relaxed", { fade: 0 });
      mesh.express("relaxed", 0);
      if (!player.voice()?.level || player.voice()?.level !== JSON.parse(mesh.voice()!).level) {
        throw Error("Voice failed to reach both players");
      }
    } else {
      player.setVisemeWeight(shape, 0.8);
      mesh.viseme(shape, 0.8);
    }
    view.draw(view.upload(mesh.step(0)));
    await compareFrame(shape, player, portrait);
    if (shape === "voice") {
      player.clearVoice();
      mesh.clearVoice();
    } else {
      player.setVisemeWeight(shape, undefined);
      mesh.viseme(shape);
    }
  }
  const tier = player.gpuTier;
  player.dispose();

  mesh.play("idle");
  const pixel = new Uint8Array(4);
  const compute = [], transfer = [], draw = [];
  for (let i = 0; i < 20; i++) {
    const start = performance.now();
    const count = mesh.step(1 / 60);
    const posed = performance.now();
    const packets = view.upload(count);
    const sent = performance.now();
    view.draw(packets);
    // Include completion in draw time, so work cannot spill into the next step.
    gl.readPixels(300, 630, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
    if (!pixel[3]) throw Error("Empty portrait");
    compute.push(posed - start);
    transfer.push(sent - posed);
    draw.push(performance.now() - sent);
  }
  mesh.free();
  for (const name of fixtures) {
    const bytes = await (await fetch("/" + name + ".clm")).arrayBuffer();
    const surface = canvas();
    document.body.append(surface);
    const reference = await Player.create(wasm, surface, bytes, { background: "transparent" });
    reference.frame(undefined, { padding: 0.03 });
    reference.pause();
    const output = canvas();
    const context = output.getContext("webgl2", { antialias: false, depth: false, preserveDrawingBuffer: true })!;
    const group = new MeshPlayer(new Uint8Array(bytes), context.getParameter(context.MAX_TEXTURE_SIZE));
    const groupView = renderer(context, group, memory);
    groupView.draw(groupView.upload(group.step(0)));
    if (context.getError() !== context.NO_ERROR) throw Error("WebGL failure: " + name);
    await compareFrame(name, reference, output);
    group.free();
    context.getExtension("WEBGL_lose_context")?.loseContext();
    reference.dispose();
    surface.remove();
  }
  const mean = (ms: number[]) => ms.reduce((a, b) => a + b, 0) / ms.length;
  return { tier, errors, ms: { compute: mean(compute), upload: mean(transfer), drawAndRead: mean(draw) } };
}
