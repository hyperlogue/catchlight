import { afterEach, beforeEach, expect, test } from "bun:test";

import { FakeGpu, FakePlayer, fakePlayerWasm } from "./fakes.js";
import { TextureLoader } from "./textures.js";
import type { PlayerModule, WasmGpu } from "./wasm.js";

interface Job {
  bytes: Uint8Array;
  stored: number;
}

class FakeWorker {
  static made: FakeWorker[] = [];
  static refuses = false;
  /** Whether they answer, each job in a task of its own. */
  static works = true;
  static answers: Uint8Array[] = [];
  jobs: Job[] = [];
  ended = false;
  onmessage: (event: { data: Uint8Array | undefined }) => void = () => {};
  onerror: () => void = () => {};
  constructor() {
    if (FakeWorker.refuses) throw new Error("not on this page");
    FakeWorker.made.push(this);
  }
  postMessage(message: Job | WebAssembly.Module): void {
    if (message instanceof WebAssembly.Module) return;
    this.jobs.push(message);
    if (FakeWorker.works) setTimeout(() => this.answer(), 0);
  }
  /** A texture decodes to the byte it is stored as, and 0 cannot be decoded. */
  answer(): void {
    const job = this.jobs.shift();
    if (!job || this.ended) return;
    if (job.bytes[0]) FakeWorker.answers.push(job.bytes);
    this.onmessage({ data: job.bytes[0] ? job.bytes : undefined });
  }
  terminate(): void {
    this.ended = true;
  }
}

const saved = globalThis.Worker;
const cores = navigator.hardwareConcurrency;
const setCores = (value: number) => Object.defineProperty(navigator, "hardwareConcurrency", { value, configurable: true });
beforeEach(() => {
  setCores(8);
  FakeWorker.made = [];
  FakeWorker.refuses = false;
  FakeWorker.works = true;
  FakeWorker.answers = [];
  globalThis.Worker = FakeWorker as unknown as typeof Worker;
});
afterEach(() => {
  setCores(cores);
  globalThis.Worker = saved;
});

const EMPTY = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);

/** A file of textures with so many million texels, each one byte: 1, 2, 3 and so on. */
function file(...sizes: number[]) {
  const wasm: PlayerModule = {
    ...fakePlayerWasm().module,
    compiledModule: () => new WebAssembly.Module(EMPTY),
    texturePlaces: () => new Uint32Array(sizes.flatMap((size, k) => [k, k + 1, 4, size * 1e6])),
  };
  const clm = new Uint8Array(sizes.map((_, k) => k + 1));
  /** By place in the file: what a worker gave, or nothing where the page's thread decoded it. */
  const loaded: [number, number | undefined][] = [];
  const player = Object.assign(new FakePlayer(), {
    texturesToLoad: () => Uint32Array.from(sizes.keys()),
    loadTexture: (_gpu: WasmGpu, index: number, prepared?: Uint8Array) => void loaded.push([index, prepared?.[0]]),
  });
  const load = async (textures: TextureLoader) => await textures.load(player, new FakeGpu());
  return { wasm, clm, player, loaded, load, open: () => new TextureLoader(wasm, clm) };
}

const places = (loaded: [number, number | undefined][]) => loaded.map(([index]) => index).sort((a, b) => a - b);
const jobs = () => FakeWorker.made.map((worker) => worker.jobs.map(({ bytes }) => bytes[0]));

test("workers take the largest textures, and the page's thread the smallest meanwhile", async () => {
  const { open, load, loaded } = file(1, 6, 2, 5, 0.5, 4, 3, 0.2);
  const textures = open();
  expect(jobs()).toEqual([[2], [4], [6], [7]]);
  expect(FakeWorker.made[0]?.jobs[0]?.stored).toBe(4);
  await load(textures);
  expect(loaded.slice(0, 2)).toEqual([[7, undefined], [4, undefined]]);
  expect(places(loaded)).toEqual([0, 1, 2, 3, 4, 5, 6, 7]);
  const given = loaded.filter(([, byte]) => byte !== undefined);
  expect(given.length).toBeGreaterThanOrEqual(4);
  expect(given.every(([index, byte]) => byte === index + 1)).toBe(true);
  expect(FakeWorker.made.every(({ ended }) => ended)).toBe(true);
});

test("a worker decodes no further ahead than it is allowed memory for, which is given back", async () => {
  const { open, load, loaded } = file(...Array.from({ length: 24 }, () => 4));
  const textures = open();
  await Bun.sleep(30);
  expect(jobs().flat()).toEqual([]);
  expect(FakeWorker.answers.length).toBe(4);
  await load(textures);
  expect(loaded.slice(0, 4).every(([, byte]) => byte !== undefined)).toBe(true);
  expect(FakeWorker.answers.length).toBeGreaterThan(4);
  expect(FakeWorker.answers.every(({ byteLength }) => byteLength === 0)).toBe(true);
  expect(places(loaded)).toEqual(Array.from({ length: 24 }, (_, k) => k));
});

test("loads nothing that the first frame does without", async () => {
  const { open, load, player, loaded } = file(6, 5, 1, 0.5);
  player.texturesToLoad = () => Uint32Array.of(1, 2);
  await load(open());
  expect(places(loaded)).toEqual([1, 2]);
});

test("has as many workers as there is work and cores for", () => {
  file(1, 2).open();
  expect(FakeWorker.made.length).toBe(0);
  file(5, 4).open();
  expect(FakeWorker.made.length).toBe(2);
  setCores(2);
  file(5, 5, 5, 5, 5).open();
  expect(FakeWorker.made.length).toBe(3);
});

test("loads every texture where there are no workers, or no module for them", async () => {
  FakeWorker.refuses = true;
  const refused = file(5, 6, 7);
  await refused.load(refused.open());
  expect(refused.loaded).toEqual([[0, undefined], [1, undefined], [2, undefined]]);

  globalThis.Worker = undefined as unknown as typeof Worker;
  const without = file(5, 6, 7);
  await without.load(without.open());
  expect(places(without.loaded)).toEqual([0, 1, 2]);

  const { wasm, clm, load, loaded } = file(5, 6, 7);
  await load(new TextureLoader({ ...wasm, compiledModule: () => undefined }, clm));
  expect(places(loaded)).toEqual([0, 1, 2]);
});

test("leaves what a failed worker had begun to the first frame", async () => {
  FakeWorker.works = false;
  const { open, load, loaded } = file(5, 6, 3, 0.5);
  const textures = open();
  expect(jobs()).toEqual([[2], [1], [3]]);
  FakeWorker.made[1]?.onerror();
  await load(textures);
  expect(places(loaded)).toEqual([3]);
  expect(FakeWorker.made.every(({ ended }) => ended)).toBe(true);
});

test("gives up workers that never answer, and what cannot be loaded", async () => {
  FakeWorker.works = false;
  const { setTimeout } = globalThis;
  const waits: number[] = [];
  globalThis.setTimeout = ((run: () => void, ms: number) => (waits.push(ms), setTimeout(run, 0))) as typeof setTimeout;
  try {
    const { open, load, player } = file(5, 6);
    player.loadTexture = () => {
      throw new Error("too large");
    };
    await load(open());
    expect(waits).toEqual([3000]);
  } finally {
    globalThis.setTimeout = setTimeout;
  }
});
