/** What a pointer finds on a player's canvas. */

import type { WasmHitTester, WasmViewport } from "./wasm.js";

export interface HitTesterOptions {
  /** The least alpha, 1..255, a point needs to count. 10 when unset. */
  threshold?: number;
  /**
   * The gap, in CSS pixels, between the points a radius is sampled at.
   * Anything narrower can fall between them. 2 when unset.
   */
  spacing?: number;
  /**
   * How much alpha to keep: one value per `detail` by `detail` texels of each
   * texture. 2, the default, takes a quarter of the memory 1 does, and 4 a
   * sixteenth, for edges that are less exact.
   */
  detail?: 1 | 2 | 4;
}

/** The longest the page is held up at a time while textures are decoded. */
const SLICE_MS = 8;

/**
 * Answers whether the model draws under a point. Made by
 * [`Player.hitTester`], because it keeps the alpha of every texture the
 * model has, which a page that never asks should not pay for.
 */
export class HitTester {
  #wasm: WasmHitTester | undefined;
  #view: WasmViewport;
  #canvas: HTMLCanvasElement;
  #spacing: number;
  #released: (tester: HitTester) => void;

  /** @internal */
  constructor(
    wasm: WasmHitTester,
    view: WasmViewport,
    canvas: HTMLCanvasElement,
    spacing: number,
    released: (tester: HitTester) => void,
  ) {
    this.#wasm = wasm;
    this.#view = view;
    this.#canvas = canvas;
    this.#spacing = spacing;
    this.#released = released;
  }

  /**
   * Whether the model, as posed now, draws within `radius` CSS pixels of
   * `(x, y)`, measured from the canvas's top-left as `offsetX` and `offsetY`
   * are. Whatever the background, only the model counts. Computed from the
   * model's meshes and textures rather than read from the picture, so it
   * waits on no frame and is cheap enough to call per pointer move; soft
   * edges may differ from the picture by a pixel or two. False once disposed,
   * and on a canvas with no box.
   */
  hit(x: number, y: number, radius = 0): boolean {
    const { clientWidth, clientHeight } = this.#canvas;
    if (!this.#wasm || !(clientWidth > 0 && clientHeight > 0)) return false;
    const reach = Math.max(0, radius);
    return this.#wasm.hit(
      this.#view,
      x / clientWidth,
      y / clientHeight,
      reach / clientWidth,
      reach / clientHeight,
      this.#spacing / clientWidth,
      this.#spacing / clientHeight,
    );
  }

  /** Frees the alpha it holds. Disposing the player does this too. */
  dispose(): void {
    const wasm = this.#wasm;
    if (!wasm) return;
    this.#wasm = undefined;
    this.#released(this);
    wasm.free();
  }
}

/**
 * Decodes every texture's alpha, yielding to the page between slices.
 * `abandoned` is asked after each yield; false when it answered true.
 */
export async function prepare(wasm: WasmHitTester, abandoned: () => boolean): Promise<boolean> {
  let since = performance.now();
  const textures = wasm.textures();
  for (let index = 0; index < textures; index += 1) {
    wasm.prepare(index);
    if (performance.now() - since < SLICE_MS) continue;
    await new Promise((resume) => setTimeout(resume, 0));
    if (abandoned()) return false;
    since = performance.now();
  }
  return true;
}

export function resolveOptions({ threshold, spacing, detail }: HitTesterOptions): {
  threshold: number;
  spacing: number;
  detail: number;
} {
  return {
    threshold: finite(threshold) ? Math.min(255, Math.max(1, Math.round(threshold))) : 10,
    spacing: finite(spacing) && spacing > 0 ? spacing : 2,
    detail: detail === 1 || detail === 4 ? detail : 2,
  };
}

function finite(value: number | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value);
}
