/**
 * Decodes a model's textures and puts them on the GPU, so that the first
 * frame need not. For a large model, workers decode from the largest texture
 * on, as soon as there is a file. Once the model is read and the GPU open, the
 * page's thread takes what they give, and decodes from the smallest on while
 * they give nothing. It pauses every few milliseconds for the page.
 */

import type { PlayerModule, WasmGpu, WasmPlayer } from "./wasm.js";

/** More are hardly faster, and each takes memory. */
const MOST_WORKERS = 4;
/** What is worth a worker: one takes a while to start. */
const TEXELS_A_WORKER = 4_000_000;
/** How far a worker may be ahead of the GPU: memory for it against time it waits. */
const TEXELS_AHEAD = 2_000_000;
const PAUSE_MS = 5;
/** For how long the workers may be silent with nothing else to do. */
const PATIENCE_MS = 3000;

/**
 * What a worker runs: the page's module, with memory of its own. Decoding
 * calls nothing outside of it, so that every import can be a stub. Kept in a
 * string for want of a file that every bundler would find.
 */
const SCRIPT = `onmessage = ({ data: module }) => {
  const stubs = {};
  for (const { module: from, name } of WebAssembly.Module.imports(module)) (stubs[from] ??= {})[name] = () => {};
  const wasm = new WebAssembly.Instance(module, stubs).exports;
  onmessage = ({ data: { bytes, stored } }) => {
    const at = wasm.__wbindgen_malloc(bytes.length, 1);
    new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
    const [start, length] = wasm.prepareTexture(at, bytes.length, stored);
    if (!start) return postMessage(undefined);
    const prepared = new Uint8Array(wasm.memory.buffer, start, length).slice();
    wasm.__wbindgen_free(start, length, 1);
    postMessage(prepared, [prepared.buffer]);
  };
};`;

interface Texture {
  /** Its place in the file. */
  index: number;
  start: number;
  end: number;
  stored: number;
  texels: number;
}

interface Helper {
  worker: Worker;
  /** What it was asked for and has not given yet, in order. */
  asked: Texture[];
  /** Of what it was asked for and the GPU does not have yet. */
  texels: number;
}

interface Decoded {
  texture: Texture;
  helper: Helper;
  /** Nothing when it could not be decoded. */
  prepared: Uint8Array | undefined;
}

export class TextureLoader {
  #clm: Uint8Array;
  /** What nobody has begun with, the largest first. */
  #textures: Texture[] = [];
  #helpers: Helper[] = [];
  #decoded: Decoded[] = [];
  #heard: () => void = () => {};
  /** The script's, kept until the workers end, as not every engine reads it at once. */
  #url: string | undefined;

  constructor(wasm: PlayerModule, clm: Uint8Array) {
    this.#clm = clm;
    const places = [...wasm.texturePlaces(clm)];
    while (places.length > 0) {
      const [start, end, stored, texels] = places.splice(0, 4) as [number, number, number, number];
      this.#textures.push({ index: this.#textures.length, start, end, stored, texels });
    }
    const texels = this.#textures.reduce((sum, texture) => sum + texture.texels, 0);
    this.#textures.sort((a, b) => b.texels - a.texels);
    const module = wasm.compiledModule?.();
    if (!module || typeof Worker === "undefined") return;
    const cores = navigator.hardwareConcurrency || 2;
    const count = Math.min(MOST_WORKERS, cores - 1, Math.floor(texels / TEXELS_A_WORKER));
    try {
      while (this.#helpers.length < count) this.#helpers.push(this.#hire(module));
    } catch {
      // The page may have none.
      this.dispose();
    }
    this.#ask();
  }

  /** Puts the textures on `gpu` that the first frame of `player` needs, and ends the workers. */
  async load(player: WasmPlayer, gpu: WasmGpu): Promise<void> {
    const needed = new Set(player.texturesToLoad());
    this.#textures = this.#textures.filter(({ index }) => needed.has(index));
    let pause = performance.now() + PAUSE_MS;
    for (;;) {
      const decoded = this.#decoded.shift();
      const texture = decoded?.texture ?? this.#textures.pop();
      if (texture) {
        try {
          if (needed.has(texture.index)) player.loadTexture(gpu, texture.index, decoded?.prepared);
        } catch {
          // The first frame tries again, and then tells what is wrong.
        }
        if (decoded) {
          decoded.helper.texels -= texture.texels;
          release(decoded.prepared);
        }
        this.#ask();
      } else if (this.#helpers.some(({ asked }) => asked.length > 0)) {
        await this.#next();
      } else {
        break;
      }
      if (performance.now() > pause) {
        await nextTask();
        pause = performance.now() + PAUSE_MS;
      }
    }
    this.dispose();
  }

  /** Ends the workers. What they have not decoded is left to the first frame. */
  dispose(): void {
    if (this.#url) URL.revokeObjectURL(this.#url);
    for (const { worker } of this.#helpers.splice(0)) worker.terminate();
    this.#heard();
  }

  #hire(module: WebAssembly.Module): Helper {
    this.#url ??= URL.createObjectURL(new Blob([SCRIPT], { type: "text/javascript" }));
    const worker = new Worker(this.#url);
    const helper: Helper = { worker, asked: [], texels: 0 };
    worker.onmessage = ({ data }: MessageEvent<Uint8Array | undefined>) => {
      const texture = helper.asked.shift();
      if (!texture) return;
      this.#decoded.push({ texture, helper, prepared: data });
      this.#heard();
    };
    worker.onerror = () => this.dispose();
    worker.postMessage(module);
    return helper;
  }

  /** Gives every worker enough to do. */
  #ask(): void {
    for (const helper of this.#helpers) {
      while (helper.texels < TEXELS_AHEAD) {
        const texture = this.#textures.shift();
        if (!texture) return;
        helper.asked.push(texture);
        helper.texels += texture.texels;
        const bytes = this.#clm.slice(texture.start, texture.end);
        helper.worker.postMessage({ bytes, stored: texture.stored }, [bytes.buffer]);
      }
    }
  }

  /** Waits for a worker, or gives them up. */
  #next(): Promise<void> {
    return new Promise((resolve) => {
      const timer = setTimeout(() => this.dispose(), PATIENCE_MS);
      this.#heard = () => {
        clearTimeout(timer);
        resolve();
      };
    });
  }
}

/** Gives memory back at once, which the garbage collector would do much later. */
function release(bytes: Uint8Array | undefined): void {
  const buffer = bytes?.buffer as { transfer?(length: number): unknown } | undefined;
  buffer?.transfer?.(0);
}

/**
 * Settles in a later task, before which the browser does what was asked of it.
 * A timer would wait for some milliseconds.
 */
export function nextTask(): Promise<void> {
  return new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => {
      port1.close();
      resolve();
    };
    port2.postMessage(undefined);
  });
}
