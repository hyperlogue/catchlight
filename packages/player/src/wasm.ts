/**
 * The wasm module's JS surface, declared structurally so the host injects the
 * module and tests can supply a fake. The editor's module has all of it too.
 */

import type { ShapeReader } from "./playback.js";

/**
 * Members are required: `Viewport`'s construct signature checks parameters
 * contravariantly, so optional members would stop the generated module from
 * being assignable to [`PlayerModule`].
 */
export interface WasmOwned {
  free(): void;
  [Symbol.dispose](): void;
}

/**
 * Acquired from the first canvas. On WebGL2 the device is that canvas's
 * context and later canvases are fed pixels; WebGPU only asks for its format.
 */
export interface WasmGpu extends WasmOwned {
  /** `max_texture_dimension_2d`; the viewport goes black silently past it. */
  maxSize(): number;
  /** `"webgpu"` or `"webgl2"`. For display; never branch on it. */
  tier(): string;
}

/** Every handle on one puppet is freed apart from the rest. */
export interface WasmPlayer extends WasmOwned {
  loadWarnings(): string[];
  /** The textures of the file that the first frame needs, by their places in it. */
  texturesToLoad(): Uint32Array;
  /** Puts a texture of the file on the GPU, as a worker decoded it or from the file. Before the first frame only. */
  loadTexture(gpu: WasmGpu, index: number, prepared?: Uint8Array): void;
  modelStats(): string;
  clips(): string[];
  expressions(): string[];
  visemes(): string[];
  controls(): string[];
  /** JSON `Param[]`. */
  params(): string;
  zones(): string[];
  /** As `bounds`; also `undefined` for a zone the model does not mark. */
  zoneBounds(zone: string): Float32Array | undefined;

  setParam(id: string, value: number): boolean;
  paramValue(id: string): number | undefined;
  /** `undefined` clears the control's live value. */
  setControl(name: string, value: number | undefined): void;
  setExpressionWeight(name: string, weight: number | undefined): void;
  setVisemeWeight(name: string, weight: number | undefined): void;
  clearInputs(): void;
  /** JSON `LiveInputs`. */
  inputs(): string;
  /** A mono voice's next samples, which the mouth follows. */
  pushVoice(samples: Float32Array, sampleRate: number, reader?: ShapeReader): void;
  /** How far, in seconds, the mouth runs behind a voice at `sampleRate` Hz. */
  voiceLatency(sampleRate: number): number;
  /** The visemes a voice drives; lip sync leaves every other at zero. */
  lipSyncVisemes(): string[];
  /** JSON `Voice`; `undefined` with no voice. */
  voice(): string | undefined;
  clearVoice(): void;
  /** Eases `name` in over `seconds`, and out after `hold`; `undefined` eases all out. */
  express(
    name: string | undefined,
    weight: number,
    seconds: number,
    hold: number | undefined,
  ): boolean;
  /** A world point to look at; ahead again with either `undefined`. */
  lookAt(x: number | undefined, y: number | undefined): void;
  /** How far the head turns after the eyes, against how far it turns by itself. */
  setHeadTurn(amount: number): void;
  setBlinking(blinking: boolean): void;
  blinking(): boolean;
  play(clip: string): boolean;
  stop(): void;
  /** JSON `Playing`; `undefined` when nothing plays. */
  playing(): string | undefined;
  setMotionPaused(paused: boolean): void;
  motionPaused(): boolean;
  motionRunning(): boolean;
  /**
   * Posed world box `[min_x, min_y, max_x, max_y]`, Y-up; `undefined` when
   * nothing draws.
   */
  bounds(): Float32Array | undefined;
  /**
   * The edges of every drawn part's mesh as posed now, the parts back to
   * front: `x0, y0, x1, y1` per edge in fractions of `viewport`'s canvas from
   * its top-left, without those wholly off it. `undefined` while a frame is
   * being drawn.
   */
  meshEdges(viewport: WasmViewport): Float32Array | undefined;
  /**
   * JSON `MotionResponseSample[]`, its points in fractions of `viewport`'s
   * canvas; `undefined` while a frame is being drawn.
   */
  motionResponses(viewport: WasmViewport): string | undefined;
}

export interface WasmFrame {
  /** Device pixels, not CSS size. */
  width: number;
  height: number;
  /**
   * `width * height * 4` sRGB bytes, RGBA whatever the surface prefers, with
   * straight alpha, top row first.
   */
  rgba: Uint8Array;
}

export interface WasmViewport extends WasmOwned {
  /** At most one frame follows. */
  invalidate(): void;
  /**
   * The world point `[x, y]`, Y-up, at fractions `(x, y)` of the canvas from
   * its top-left; `undefined` while a frame is being drawn.
   */
  worldAt(x: number, y: number): Float32Array | undefined;
  /** The inverse of `worldAt`: where the world point `(x, y)` is drawn. */
  canvasAt(x: number, y: number): Float32Array | undefined;
  /** Device pixels; the caller has already resized the canvas. */
  resize(width: number, height: number): void;
  setCamera(centerX: number, centerY: number, height: number): void;
  moveCamera(centerX: number, centerY: number, height: number, duration: number, easing: string, fit: boolean): void;
  /** Opaque sRGB, each channel 0..1. */
  setBackground(red: number, green: number, blue: number): void;
  /** Shows the page wherever the model does not draw, until `setBackground`. */
  setTransparent(): void;
  /** Idempotent. */
  start(): void;
  /** Idempotent; `start` works again afterwards. */
  stop(): void;
  /**
   * Redraws the current frame, advancing nothing, and answers it as rendered.
   * Browser tests need it too: headless Chromium with WebGPU never composites
   * the canvas, so screenshots are blank.
   */
  readback(): Promise<WasmFrame>;
}

/** Holds the alpha of a player's textures once each has been prepared. */
export interface WasmHitTester extends WasmOwned {
  /** How many textures `prepare` takes. */
  textures(): number;
  /** Decodes one texture's alpha; tens of milliseconds for a large one. */
  prepare(index: number): void;
  /**
   * Whether the model, as posed now, draws within the radii of `(x, y)` on
   * `viewport`, sampling every `spacing`. All are fractions of the canvas.
   */
  hit(
    viewport: WasmViewport,
    x: number,
    y: number,
    radiusX: number,
    radiusY: number,
    spacingX: number,
    spacingY: number,
  ): boolean;
  /** JSON `Touch` for the point `(x, y)`, fractions of the canvas; `undefined` where nothing draws. */
  touch(viewport: WasmViewport, x: number, y: number): string | undefined;
}

/**
 * `Gpu.acquire` takes a canvas because WebGL2 enumerates adapters from a
 * canvas context; everything after it is synchronous.
 */
export interface PlayerModule {
  Gpu: { acquire(canvas: HTMLCanvasElement): Promise<WasmGpu> };
  /** Throws a string when the `.clm` bytes cannot be read. */
  Player: new (clm: Uint8Array) => WasmPlayer;
  Viewport: new (
    gpu: WasmGpu,
    player: WasmPlayer,
    canvas: HTMLCanvasElement,
  ) => WasmViewport;
  /** `threshold` is 1..255; `detail` is texture texels per one kept, per axis. */
  HitTester: new (player: WasmPlayer, threshold: number, detail: number) => WasmHitTester;
  /** For workers to run it too; the editor's module has none. */
  compiledModule?: () => WebAssembly.Module | undefined;
  /** Start, end, encoding and texel count of each texture in a `.clm` file. */
  texturePlaces(clm: Uint8Array): Uint32Array;
}
