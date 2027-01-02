import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { FakePlayer, fakePlayerWasm } from "./fakes.js";
import type { Touch } from "./hit.js";
import { Player } from "./player.js";

const saved = { ResizeObserver: globalThis.ResizeObserver, window: globalThis.window };
let resized: (() => void) | undefined;

beforeEach(() => {
  globalThis.window = { devicePixelRatio: 1 } as unknown as Window & typeof globalThis;
  globalThis.ResizeObserver = class {
    #report: ResizeObserverCallback;
    constructor(report: ResizeObserverCallback) {
      this.#report = report;
    }
    observe(canvas: HTMLCanvasElement): void {
      resized = () => {
        const contentRect = { width: canvas.clientWidth, height: canvas.clientHeight };
        const entry = { contentRect } as unknown as ResizeObserverEntry;
        this.#report([entry], this as unknown as ResizeObserver);
      };
    }
    disconnect(): void {}
    unobserve(): void {}
  } as unknown as typeof ResizeObserver;
});

afterEach(() => {
  globalThis.ResizeObserver = saved.ResizeObserver;
  if (saved.window === undefined) delete (globalThis as { window?: unknown }).window;
  else globalThis.window = saved.window;
});

async function open() {
  const wasm = fakePlayerWasm((player) => {
    player.box = [-1, 0, 1, 4];
    player.zoneBoxes.set("head", [-1, 3, 1, 5]);
    player.names.clips = ["wave"];
    player.warnings = ["a node was moved"];
  });
  const canvas = { clientWidth: 200, clientHeight: 200, width: 0, height: 0 };
  const player = await Player.create(
    wasm.module,
    canvas as unknown as HTMLCanvasElement,
    new ArrayBuffer(4),
    { background: [1, 0.5, 0] },
  );
  return { wasm, canvas, player, fake: wasm.players[0]!, view: wasm.viewports[0]! };
}

describe("a player", () => {
  test("draws all of its model as soon as it is made", async () => {
    const { player, view } = await open();
    expect(view.started).toBe(1);
    expect(view.background).toEqual([1, 0.5, 0]);
    expect(view.size).toEqual([200, 200]);
    expect(view.camera?.slice(0, 2)).toEqual([0, 2]);
    expect(player.loadWarnings).toEqual(["a node was moved"]);
  });

  test("plays the clips it names and repaints", async () => {
    const { player, view } = await open();
    const before = view.invalidated;
    expect(player.clips()).toEqual(["wave"]);
    expect(player.play("wave")).toBe(true);
    expect(player.play("bow")).toBe(false);
    expect(player.playing()?.name).toBe("wave");
    expect(view.invalidated).toBeGreaterThan(before);
  });

  test("keeps a zone in frame as the canvas changes shape, until the camera is set", async () => {
    const { player, view, canvas } = await open();
    expect(player.frame("head", { padding: 0 })).toBe(true);
    expect(view.camera).toEqual([0, 4, 2]);

    canvas.clientWidth = 100;
    resized?.();
    expect(view.camera).toEqual([0, 4, 4]);

    player.setCamera({ center: [1, 1], height: 3 });
    canvas.clientWidth = 50;
    resized?.();
    expect(view.camera).toEqual([1, 1, 3]);
  });

  test("animates a zone once and keeps the move on a failed fit", async () => {
    const { player, view, canvas } = await open();
    expect(player.frame("head", { padding: 0, transition: {} })).toBe(true);
    expect(view.move).toEqual([0, 4, 2, 1.2, "ease_in_out", true]);
    expect(player.frame("missing", { transition: {} })).toBe(false);
    expect(view.move).toEqual([0, 4, 2, 1.2, "ease_in_out", true]);
    canvas.clientWidth = 100;
    resized?.();
    expect(view.move).toBeUndefined();
    expect(view.camera).toEqual([0, 4, 4]);
  });

  test("resuming at a new pixel density preserves a move to the same framing", async () => {
    const { player, view } = await open();
    player.frame("head", { transition: {} });
    const moving = view.move;
    player.pause();
    Object.assign(window, { devicePixelRatio: 2 });
    player.resume();
    expect(view.size).toEqual([400, 400]);
    expect(view.move).toBe(moving);
  });

  test("an explicit camera move releases the fit until a cut replaces it", async () => {
    const { player, view, canvas } = await open();
    player.moveCamera({ center: [2, 3], height: 4 }, { duration: 2, easing: "ease_out" });
    canvas.clientWidth = 100;
    resized?.();
    expect(view.move).toEqual([2, 3, 4, 2, "ease_out", false]);
    player.setCamera({ center: [0, 1], height: 2 });
    expect(view.move).toBeUndefined();
    expect(view.camera).toEqual([0, 1, 2]);
  });

  test("frames a zone larger and off centre, and again as the canvas changes shape", async () => {
    const { player, view, canvas } = await open();
    expect(player.frame("head", { padding: 0, zoom: 2, offset: [50, -20] })).toBe(true);
    expect(view.camera).toEqual([-0.25, 3.9, 1]);

    canvas.clientWidth = 100;
    resized?.();
    expect(view.camera).toEqual([-0.5, 3.8, 2]);

    expect(player.frame("head", { padding: 0, zoom: 0, offset: [Number.NaN, 0] })).toBe(true);
    expect(view.camera).toEqual([0, 4, 4]);
  });

  test("leaves the camera alone for a zone the model does not mark", async () => {
    const { player, view } = await open();
    const camera = view.camera;
    expect(player.frame("tail")).toBe(false);
    expect(view.camera).toEqual(camera!);
  });

  test("shows the page behind it when asked, and a colour again afterwards", async () => {
    const wasm = fakePlayerWasm();
    const canvas = { clientWidth: 200, clientHeight: 200, width: 0, height: 0 };
    const player = await Player.create(
      wasm.module,
      canvas as unknown as HTMLCanvasElement,
      new ArrayBuffer(4),
      { background: "transparent" },
    );
    const view = wasm.viewports[0]!;
    expect(view.background).toBe("transparent");

    player.setBackground([0, 0, 1]);
    expect(view.background).toEqual([0, 0, 1]);
    player.setBackground("transparent");
    expect(view.background).toBe("transparent");
  });

  test("a hit tester prepares every texture, then asks in fractions of the canvas", async () => {
    const { player, view, wasm, fake } = await open();
    const tester = await player.hitTester();
    const made = wasm.testers[0]!;
    expect([made.player, made.threshold, made.detail]).toEqual([fake, 10, 2]);
    expect(made.prepared).toEqual([0, 1]);

    expect(tester.hit(50, 150, 25)).toBe(false);
    expect(made.asked).toEqual([view, 0.25, 0.75, 0.125, 0.125, 0.01, 0.01]);
    made.answer = true;
    expect(tester.hit(100, 100)).toBe(true);
    expect(made.asked?.slice(1, 5)).toEqual([0.5, 0.5, 0, 0]);
  });

  test("a hit tester scales each axis by the canvas's own, and misses with no box", async () => {
    const { player, wasm, canvas } = await open();
    const tester = await player.hitTester();
    const made = wasm.testers[0]!;
    made.answer = true;
    canvas.clientWidth = 400;
    canvas.clientHeight = 100;
    expect(tester.hit(100, 50, 20)).toBe(true);
    expect(made.asked?.slice(1)).toEqual([0.25, 0.5, 0.05, 0.2, 0.005, 0.02]);

    made.asked = undefined;
    canvas.clientWidth = 0;
    expect(tester.hit(0, 0, 25)).toBe(false);
    expect(made.asked).toBeUndefined();
  });

  test("a touch names what the model draws at a point", async () => {
    const { player, wasm, view, canvas } = await open();
    const tester = await player.hitTester();
    const made = wasm.testers[0]!;
    expect(tester.touch(50, 150)).toBeUndefined();
    expect(made.touchedAt).toEqual([view, 0.25, 0.75]);

    const touch: Touch = {
      parts: [
        { id: "root/hair", name: "hair", zones: ["full_body", "head"] },
        { id: "root/face", name: "face", zones: ["full_body", "head"] },
      ],
      band: "above_chest",
    };
    made.touched = JSON.stringify(touch);
    expect(tester.touch(50, 150)).toEqual(touch);

    canvas.clientWidth = 0;
    made.touchedAt = undefined;
    expect(tester.touch(50, 150)).toBeUndefined();
    expect(made.touchedAt).toBeUndefined();
    tester.dispose();
    canvas.clientWidth = 200;
    expect(tester.touch(50, 150)).toBeUndefined();
  });

  test("a hit tester takes its threshold, spacing and detail", async () => {
    const { player, wasm } = await open();
    const tester = await player.hitTester({ threshold: 128, spacing: 8, detail: 4 });
    const made = wasm.testers[0]!;
    expect([made.threshold, made.detail]).toEqual([128, 4]);
    tester.hit(0, 0, 10);
    expect(made.asked?.slice(5)).toEqual([0.04, 0.04]);

    await player.hitTester({ threshold: 0, spacing: -1, detail: 3 as 1 });
    const defaulted = wasm.testers[1]!;
    expect([defaulted.threshold, defaulted.detail]).toEqual([1, 2]);
  });

  test("a disposed hit tester is freed once and hits nothing", async () => {
    const { player, wasm } = await open();
    const tester = await player.hitTester();
    const made = wasm.testers[0]!;
    made.answer = true;
    tester.dispose();
    tester.dispose();
    expect(made.freed).toBe(1);
    expect(tester.hit(100, 100)).toBe(false);
    player.dispose();
    expect(made.freed).toBe(1);
  });

  test("a player disposed while a hit tester is being prepared makes none", async () => {
    const { player, wasm } = await open();
    const now = performance.now;
    let clock = 0;
    // Every texture overruns its slice, so each is followed by a yield.
    performance.now = () => (clock += 10);
    try {
      const making = player.hitTester();
      const made = wasm.testers[0]!;
      expect(made.prepared).toEqual([0]);
      player.dispose();
      await expect(making).rejects.toThrow("disposed");
      expect(made.prepared).toEqual([0]);
      expect(made.freed).toBe(1);
    } finally {
      performance.now = now;
    }
  });

  test("disposing the player frees its hit testers, and it makes no more", async () => {
    const { player, wasm } = await open();
    const tester = await player.hitTester();
    wasm.testers[0]!.answer = true;
    player.dispose();
    expect(wasm.testers[0]!.freed).toBe(1);
    expect(tester.hit(100, 100)).toBe(false);
    await expect(player.hitTester()).rejects.toThrow("disposed");
    expect(wasm.testers.length).toBe(1);
  });

  test("shows an expression the model has, with defaults a page need not give", async () => {
    const { player, fake, view } = await open();
    fake.names.expressions = ["happy"];
    const before = view.invalidated;
    expect(player.express("happy")).toBe(true);
    expect(fake.expressed).toEqual(["happy", 1, 0.3, undefined]);
    expect(view.invalidated).toBeGreaterThan(before);
    expect(player.express("happy", { weight: 0.5, fade: 1, hold: 2 })).toBe(true);
    expect(fake.expressed).toEqual(["happy", 0.5, 1, 2]);
    expect(player.express("smug")).toBe(false);
    expect(fake.expressed?.[0]).toBe("happy");
    expect(player.express(undefined, { fade: 0 })).toBe(true);
    expect(fake.expressed).toEqual([undefined, 1, 0, undefined]);

    player.dispose();
    expect(player.express("happy")).toBe(false);
  });

  test("looks at a point on or off the canvas, and ahead again", async () => {
    const { player, fake, view } = await open();
    player.setCamera({ center: [1, 2], height: 2 });
    player.lookAt(150, 50);
    expect(fake.looking).toEqual([1.5, 2.5]);
    player.lookAt(-100, 300);
    expect(fake.looking).toEqual([-1, 0]);

    view.drawing = true;
    player.lookAt(100, 100);
    expect(fake.looking).toEqual([-1, 0]);
    view.drawing = false;

    const before = view.invalidated;
    player.lookAt();
    expect(fake.looking).toBeUndefined();
    expect(view.invalidated).toBeGreaterThan(before);
  });

  test("sets how far the head turns after the eyes", async () => {
    const { player, fake, view } = await open();
    const before = view.invalidated;
    player.setHeadTurn(1.5);
    expect(fake.headTurn).toBe(1.5);
    expect(view.invalidated).toBeGreaterThan(before);

    player.dispose();
    player.setHeadTurn(2);
    expect(fake.headTurn).toBe(1.5);
  });

  test("tells where a zone is drawn on the canvas", async () => {
    const { player, canvas, view } = await open();
    player.setCamera({ center: [0, 4], height: 4 });
    expect(player.zoneRect("head")).toEqual({ x: 50, y: 50, width: 100, height: 100 });
    expect(player.zoneRect("tail")).toBeUndefined();

    canvas.clientWidth = 400;
    expect(player.zoneRect("head")).toEqual({ x: 100, y: 50, width: 200, height: 100 });

    view.drawing = true;
    expect(player.zoneRect("head")).toBeUndefined();
    view.drawing = false;
    canvas.clientWidth = 0;
    expect(player.zoneRect("head")).toBeUndefined();
  });

  test("gives its mesh edges in CSS pixels of the canvas", async () => {
    const { player, fake, canvas, view } = await open();
    expect(player.meshEdges()).toEqual(new Float32Array(0));

    player.setCamera({ center: [0, 4], height: 4 });
    fake.edges = [-1, 5, 1, 3, 0, 4, 2, 6];
    canvas.clientWidth = 400;
    expect(player.meshEdges()).toEqual(new Float32Array([100, 50, 300, 150, 200, 100, 400, 0]));

    view.drawing = true;
    expect(player.meshEdges()).toEqual(new Float32Array(0));
    view.drawing = false;
    canvas.clientHeight = 0;
    expect(player.meshEdges()).toEqual(new Float32Array(0));
    canvas.clientHeight = 200;
    player.dispose();
    expect(player.meshEdges()).toEqual(new Float32Array(0));
  });

  test("gives its motion responses with their points in CSS pixels of the canvas", async () => {
    const { player, fake, canvas, view } = await open();
    expect(player.motionResponses()).toEqual([]);

    player.setCamera({ center: [0, 4], height: 4 });
    fake.responses = [
      { id: "root", lag: -0.25, output: -0.5, origin: [0, 5], anchor: [1, 3] },
      { id: "tip", parent: "root", lag: 0.5, output: 1, anchor: [-1, 2] },
      { id: "idle", lag: 0, output: 0 },
    ];
    canvas.clientWidth = 400;
    expect(player.motionResponses()).toEqual([
      { id: "root", lag: -0.25, output: -0.5, origin: [200, 50], anchor: [300, 150] },
      { id: "tip", parent: "root", lag: 0.5, output: 1, anchor: [100, 200] },
      { id: "idle", lag: 0, output: 0 },
    ]);

    view.drawing = true;
    expect(player.motionResponses()).toEqual([]);
    view.drawing = false;
    canvas.clientWidth = 0;
    expect(player.motionResponses()).toEqual([]);
    canvas.clientWidth = 400;
    player.dispose();
    expect(player.motionResponses()).toEqual([]);
  });

  test("blinks only once asked to", async () => {
    const { player, fake } = await open();
    expect(player.blinking()).toBe(false);
    player.setBlinking(true);
    expect([player.blinking(), fake.blinks]).toEqual([true, true]);
    player.dispose();
    expect(player.blinking()).toBe(false);
  });

  test("takes a picture of a model with no canvas on the page", async () => {
    const saved = { ImageData: globalThis.ImageData, document: globalThis.document };
    globalThis.ImageData = class {
      constructor(
        readonly data: Uint8ClampedArray,
        readonly width: number,
        readonly height: number,
      ) {}
    } as unknown as typeof ImageData;
    const canvases: { width: number; height: number }[] = [];
    globalThis.document = {
      createElement: () => {
        canvases.push({ width: 300, height: 150 });
        return canvases.at(-1);
      },
    } as unknown as Document;
    try {
      const wasm = fakePlayerWasm((player) => {
        player.box = [-1, 0, 1, 4];
        player.zoneBoxes.set("head", [-1, 3, 1, 5]);
      });
      const image = await Player.snapshot(wasm.module, new ArrayBuffer(4), {
        width: 100,
        height: 200,
        zone: "head",
        padding: 0,
      });
      const view = wasm.viewports[0]!;
      expect(canvases).toEqual([{ width: 100, height: 200 }]);
      expect(view.size).toEqual([100, 200]);
      expect(view.background).toBe("transparent");
      expect(view.camera).toEqual([0, 4, 4]);
      expect(view.started).toBe(0);
      expect([image.width, image.height]).toEqual([1, 1]);
      expect([view.freed, wasm.players[0]!.freed, wasm.gpu.freed]).toEqual([1, true, false]);

      await Player.snapshot(wasm.module, new ArrayBuffer(4), { zone: "tail", background: [0, 0, 1] });
      const whole = wasm.viewports[1]!;
      expect(whole.size).toEqual([512, 512]);
      expect(whole.background).toEqual([0, 0, 1]);
      expect(whole.camera?.slice(0, 2)).toEqual([0, 2]);
      expect(canvases).toEqual([{ width: 512, height: 512 }]);
      expect(wasm.gpu.freed).toBe(false);

      // One at a time, on the one canvas.
      const sizes: number[] = [];
      const pictures = [64, 128].map(async (width) => {
        await Player.snapshot(wasm.module, new ArrayBuffer(4), { width });
        sizes.push(canvases[0]!.width);
      });
      await Promise.all(pictures);
      expect(sizes).toEqual([64, 128]);

      // A device that fails is given up, and the next snapshot asks again.
      const failing = wasm.module.Viewport;
      wasm.module.Viewport = class {
        constructor() {
          throw "the device was lost";
        }
      } as unknown as typeof failing;
      const lost = Player.snapshot(wasm.module, new ArrayBuffer(4));
      await expect(lost).rejects.toThrow("the device was lost");
      expect(wasm.gpu.freed).toBe(true);
      wasm.module.Viewport = failing;
      await Player.snapshot(wasm.module, new ArrayBuffer(4));
      expect(canvases).toHaveLength(2);
    } finally {
      globalThis.ImageData = saved.ImageData;
      globalThis.document = saved.document;
    }
  });

  test("captures the picture as an image", async () => {
    const saved = globalThis.ImageData;
    globalThis.ImageData = class {
      constructor(
        readonly data: Uint8ClampedArray,
        readonly width: number,
        readonly height: number,
      ) {}
    } as unknown as typeof ImageData;
    try {
      const { player, view } = await open();
      view.frame = { width: 2, height: 1, rgba: new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]) };
      const image = await player.capture();
      expect([image.width, image.height]).toEqual([2, 1]);
      expect([...image.data]).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);

      player.dispose();
      await expect(player.capture()).rejects.toThrow("disposed");
    } finally {
      globalThis.ImageData = saved;
    }
  });

  test("frees everything once, and does nothing afterwards", async () => {
    const { player, fake, view, wasm } = await open();
    player.dispose();
    player.dispose();
    expect([view.freed, fake.freed, wasm.gpu.freed]).toEqual([1, true, true]);
    expect(player.closed).toBe(true);
    expect(player.play("wave")).toBe(false);
    expect(player.frame()).toBe(false);
    expect(player.clips()).toEqual([]);
    player.resume();
    expect(view.started).toBe(1);
  });

  test("reports what the wasm module throws as an error, and frees the model", async () => {
    const wasm = fakePlayerWasm();
    const { Player: Model } = wasm.module;
    const unreadable = { ...wasm.module, Player: class { constructor() { throw "not a model"; } } as unknown as typeof Model };
    const canvas = {} as HTMLCanvasElement;
    const opening = Player.create(unreadable, canvas, new Uint8Array());
    await expect(opening).rejects.toThrow("not a model");

    expect(wasm.gpu.freed).toBe(true);

    const noGpu = { ...wasm.module, Gpu: { acquire: () => Bun.sleep(5).then(() => Promise.reject("no gpu")) } };
    await expect(Player.create(noGpu, canvas, new Uint8Array())).rejects.toThrow("no gpu");
    expect(wasm.players[0]?.freed).toBe(true);
  });

  test("opens the GPU while the file is downloaded, and frees it if that fails", async () => {
    const wasm = fakePlayerWasm();
    let acquired = 0;
    const acquire = async () => (acquired++, wasm.gpu);
    const module = { ...wasm.module, Gpu: { acquire } };
    const canvas = {} as HTMLCanvasElement;
    let arrive: (file: ArrayBuffer) => void = () => {};
    const download = new Promise<ArrayBuffer>((resolve) => (arrive = resolve));
    const opening = Player.create(module, canvas, download);
    expect([acquired, wasm.players.length]).toEqual([1, 0]);
    arrive(new ArrayBuffer(4));
    (await opening).dispose();
    expect(wasm.players.length).toBe(1);

    wasm.gpu.freed = false;
    const offline = Player.create(module, canvas, Promise.reject(new Error("offline")));
    await expect(offline).rejects.toThrow("offline");
    expect(wasm.gpu.freed).toBe(true);
  });

  test("opens the GPU on a canvas of its final size, and reads the model meanwhile", async () => {
    const wasm = fakePlayerWasm();
    const canvas = { clientWidth: 200, clientHeight: 100, width: 300, height: 150 } as HTMLCanvasElement;
    let open: () => void = () => {};
    const opened = new Promise<void>((resolve) => (open = resolve));
    const sizes: number[] = [];
    const acquire = async (canvas: HTMLCanvasElement) => {
      sizes.push(canvas.width, canvas.height);
      await opened;
      return wasm.gpu;
    };
    const opening = Player.create({ ...wasm.module, Gpu: { acquire } }, canvas, new Uint8Array());
    expect(sizes).toEqual([200, 100]);
    await Bun.sleep(5);
    expect([wasm.players.length, wasm.viewports.length]).toEqual([1, 0]);
    open();
    (await opening).dispose();
    expect(wasm.viewports.length).toBe(1);
  });

  test("touches the canvas only once the textures are loaded", async () => {
    const wasm = fakePlayerWasm();
    const viewports: number[] = [];
    class Model extends FakePlayer {
      override texturesToLoad() {
        return Uint32Array.of(0, 1);
      }
      override loadTexture() {
        viewports.push(wasm.viewports.length);
      }
    }
    const module = { ...wasm.module, Player: Model, texturePlaces: () => new Uint32Array(8) };
    (await Player.create(module, {} as HTMLCanvasElement, new Uint8Array())).dispose();
    expect(viewports).toEqual([0, 0]);
    expect(wasm.viewports.length).toBe(1);
  });

  test("lets the page have its file back at once", async () => {
    const wasm = fakePlayerWasm();
    const read: number[] = [];
    const module = { ...wasm.module, texturePlaces: (clm: Uint8Array) => (read.push(...clm), new Uint32Array()) };
    const file = Uint8Array.of(1, 2, 3);
    const opening = Player.create(module, {} as HTMLCanvasElement, file.buffer);
    structuredClone(file.buffer, { transfer: [file.buffer] });
    (await opening).dispose();
    expect(read).toEqual([1, 2, 3]);
  });
});
