/** A `.clm` file playing on a canvas. */

import { fitCamera } from "./camera.js";
import type { Bounds, Camera } from "./camera.js";
import { Playback } from "./playback.js";
import type { Param } from "./playback.js";
import { Viewport } from "./viewport.js";
import type { PlayerModule, WasmGpu, WasmPlayer } from "./wasm.js";

export interface PlayerOptions {
  /** An opaque sRGB colour, each channel 0..1; dark grey when unset. */
  background?: readonly [red: number, green: number, blue: number];
}

export class Player extends Playback {
  /** What reading an older file changed to open it, worded for the user. */
  readonly loadWarnings: readonly string[];

  #gpu: WasmGpu;
  #viewport: Viewport;
  /** Fits the camera again when the canvas changes shape. */
  #refit: (() => boolean) | undefined;
  #closed = false;

  private constructor(player: WasmPlayer, gpu: WasmGpu, viewport: Viewport) {
    super(player);
    this.#gpu = gpu;
    this.#viewport = viewport;
    this.loadWarnings = player.loadWarnings();
    this.onInvalidate(() => viewport.invalidate());
    viewport.onResize(() => this.#refit?.());
  }

  /**
   * Draws the model in `clm` on `canvas` and frames all of it. `wasm` is the
   * initialized `@catchlight/player/wasm`, or the editor's module. Rejects
   * when the file cannot be read, or the browser has neither WebGPU nor
   * WebGL2.
   */
  static async create(
    wasm: PlayerModule,
    canvas: HTMLCanvasElement,
    clm: Uint8Array | ArrayBuffer,
    { background }: PlayerOptions = {},
  ): Promise<Player> {
    const model = asError(() => new wasm.Player(new Uint8Array(clm)));
    let gpu: WasmGpu | undefined;
    try {
      gpu = await wasm.Gpu.acquire(canvas);
      const device = gpu;
      const view = asError(() => new wasm.Viewport(device, model, canvas));
      const viewport = new Viewport(view, canvas, undefined, device.maxSize());
      if (background) viewport.setBackground(...background);
      const player = new Player(model, device, viewport);
      viewport.start();
      player.frame();
      return player;
    } catch (cause) {
      gpu?.free();
      model.free();
      throw cause instanceof Error ? cause : new Error(String(cause));
    }
  }

  get closed(): boolean {
    return this.#closed;
  }

  /** The names [`play`] takes. */
  clips(): string[] {
    return this.#closed ? [] : this.player.clips();
  }

  /** The names [`setExpressionWeight`] takes. */
  expressions(): string[] {
    return this.#closed ? [] : this.player.expressions();
  }

  /** The names [`setVisemeWeight`] takes. */
  visemes(): string[] {
    return this.#closed ? [] : this.player.visemes();
  }

  /** The humanoid controls the model maps, which [`setControl`] takes. */
  controls(): string[] {
    return this.#closed ? [] : this.player.controls();
  }

  params(): Param[] {
    return this.#closed ? [] : (JSON.parse(this.player.params()) as Param[]);
  }

  /** The zones the model marks. */
  zones(): string[] {
    return this.#closed ? [] : this.player.zones();
  }

  /**
   * Fits `zone`, or everything drawn, where it is now. The camera does not
   * follow it, but fits that box again when the canvas changes shape.
   * `padding` is a fraction of its size. False, with the camera unmoved, when
   * the model does not mark the zone or nothing draws in it.
   */
  frame(zone?: string, padding?: number): boolean {
    const box: Bounds | undefined =
      zone === undefined ? this.bounds() : this.zoneBounds(zone);
    if (!box) return false;
    const refit = (): boolean => {
      const camera = fitCamera(box, this.#viewport.size, padding);
      if (camera) this.#look(camera);
      return camera !== undefined;
    };
    if (!refit()) return false;
    this.#refit = refit;
    return true;
  }

  setCamera(camera: Camera): void {
    if (this.#closed) return;
    this.#refit = undefined;
    this.#look(camera);
  }

  setBackground(red: number, green: number, blue: number): void {
    if (!this.#closed) this.#viewport.setBackground(red, green, blue);
  }

  /** Stops drawing and time; [`resume`] carries on from the same pose. */
  pause(): void {
    if (!this.#closed) this.#viewport.stop();
  }

  resume(): void {
    if (!this.#closed) this.#viewport.start();
  }

  /** Frees the model and the GPU. The canvas cannot be used again on WebGL2. */
  dispose(): void {
    if (this.#closed) return;
    this.#closed = true;
    this.clearInvalidate();
    this.#viewport.dispose();
    this.player.free();
    this.#gpu.free();
  }

  #look({ center: [x, y], height }: Camera): void {
    this.#viewport.setCamera(x, y, height);
  }
}

/** The wasm module throws strings. */
function asError<T>(make: () => T): T {
  try {
    return make();
  } catch (cause) {
    throw cause instanceof Error ? cause : new Error(String(cause));
  }
}
