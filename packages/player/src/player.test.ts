import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { fakePlayerWasm } from "./fakes.js";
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
    player.warnings = ["a spine was removed"];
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
    expect(player.loadWarnings).toEqual(["a spine was removed"]);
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
    expect(player.frame("head", 0)).toBe(true);
    expect(view.camera).toEqual([0, 4, 2]);

    canvas.clientWidth = 100;
    resized?.();
    expect(view.camera).toEqual([0, 4, 4]);

    player.setCamera({ center: [1, 1], height: 3 });
    canvas.clientWidth = 50;
    resized?.();
    expect(view.camera).toEqual([1, 1, 3]);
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

  test("answers the alpha under a pointer in CSS pixels", async () => {
    const { player, view } = await open();
    view.alpha = 200;
    expect(player.alphaAt(50, 150, 25)).toBe(200);
    expect(view.asked).toEqual([50, 150, 25, 25]);
    expect(player.alphaAt(1, 2)).toBe(200);
    expect(view.asked).toEqual([1, 2, 0, 0]);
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
    view.alpha = 255;
    player.dispose();
    player.dispose();
    expect([view.freed, fake.freed, wasm.gpu.freed]).toEqual([1, true, true]);
    expect(player.closed).toBe(true);
    expect(player.alphaAt(10, 10)).toBe(0);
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

    const noGpu = { ...wasm.module, Gpu: { acquire: () => Promise.reject("no gpu") } };
    await expect(Player.create(noGpu, canvas, new Uint8Array())).rejects.toThrow("no gpu");
    expect(wasm.players[0]?.freed).toBe(true);
  });
});
