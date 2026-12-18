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

/** A part that draws at a touched point. */
export interface TouchedPart {
  id: string;
  name: string;
  /**
   * The zones it is in: `"head"`, `"full_body"`, and any of the model's own,
   * which have a dot (`"mystudio.tail"`). Without a marked full body every
   * part is in it.
   */
  zones: string[];
}

/** What a touch finds on the model. */
export interface Touch {
  /** The parts that draw at the point, front to back; never empty. */
  parts: TouchedPart[];
  /**
   * Where the point lies by height against the model's chest and waist.
   * Unset unless the model marks both.
   */
  band?: "above_chest" | "chest_to_waist" | "below_waist";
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

  /**
   * What the model, as posed now, draws at `(x, y)`, measured as [`hit`]
   * measures them: every part there, covered or not, and where on the body
   * the model's zones and landmarks put them. `undefined` where [`hit`]
   * with no radius is false. Meant for a press rather than every move: it
   * takes ten times as long as a [`hit`] on the model, though still well
   * under a millisecond.
   */
  touch(x: number, y: number): Touch | undefined {
    const { clientWidth, clientHeight } = this.#canvas;
    if (!this.#wasm || !(clientWidth > 0 && clientHeight > 0)) return undefined;
    const touch = this.#wasm.touch(this.#view, x / clientWidth, y / clientHeight);
    return touch === undefined ? undefined : (JSON.parse(touch) as Touch);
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
 * Decodes each active texture's alpha, yielding to the page between slices.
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
