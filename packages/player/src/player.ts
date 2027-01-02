/** A `.clm` file playing on a canvas. */

import { fitCamera, placeCamera } from "./camera.js";
import { HitTester, prepare, resolveOptions } from "./hit.js";
import type { HitTesterOptions } from "./hit.js";
import type { Bounds, Camera, CameraTransition } from "./camera.js";
import { boundsOf, Playback } from "./playback.js";
import type { Param } from "./playback.js";
import { fitBackingStore, Viewport } from "./viewport.js";
import { nextTask, TextureLoader } from "./textures.js";
import type { PlayerModule, WasmGpu, WasmPlayer, WasmViewport } from "./wasm.js";

/**
 * An opaque sRGB colour, each channel 0..1, or `"transparent"` to show the
 * page wherever the model does not draw.
 */
export type Background = readonly [red: number, green: number, blue: number] | "transparent";

export interface PlayerOptions {
  /** Dark grey when unset. */
  background?: Background;
}

/** A box on the canvas in CSS pixels, from its top-left. */
export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** A motion response, such as one link of a chain that sways hair, as posed now. */
export interface MotionResponseSample {
  id: string;
  /** The response it follows: the link before it in a chain. Unset when it follows none. */
  parent?: string;
  /** How far it trails what it follows, in its own units; zero once settled. */
  lag: number;
  /**
   * What it gives the param it drives, -1..1 of that param's range either
   * side of zero. Zero when it drives none.
   */
  output: number;
  /** Where the vertex whose movement it reads is drawn. Unset when it reads none. */
  origin?: [x: number, y: number];
  /**
   * Where it starts to move the model: the middle of what it is first to
   * move, which for a link of a chain is its hinge. Unset when its param
   * deforms nothing.
   */
  anchor?: [x: number, y: number];
}

export interface FrameOptions {
  /** Keep the area shared by both shots visible during the move. Resize refits and omitted transitions are immediate. */
  transition?: CameraTransition;
  /** The margin around what is framed, as a fraction of its size. 0.35 when unset. */
  padding?: number;
  /** Draws it this many times as large as the fit. 1 when unset. */
  zoom?: number;
  /** Moves it off the centre by CSS pixels, right and down. */
  offset?: readonly [x: number, y: number];
}

export interface SnapshotOptions extends Omit<FrameOptions, "transition"> {
  /** The picture's size in pixels, which `offset` counts in too. 512 each when unset. */
  width?: number;
  height?: number;
  /** The zone to frame: everything drawn when unset, or when the model does not mark it. */
  zone?: string;
  /** Transparent when unset. */
  background?: Background;
}

export class Player extends Playback {
  /** What reading an older file changed to open it, worded for the user. */
  readonly loadWarnings: readonly string[];
  readonly gpuTier: string;

  #wasm: PlayerModule;
  #gpu: WasmGpu;
  #viewport: Viewport;
  /** What a hit tester asks about: the viewport's drawing half and its element. */
  #view: WasmViewport;
  #canvas: HTMLCanvasElement;
  #testers = new Set<HitTester>();
  /** Fits the camera again when the canvas changes shape. */
  #refit: (() => boolean) | undefined;
  #closed = false;

  private constructor(
    wasm: PlayerModule,
    player: WasmPlayer,
    gpu: WasmGpu,
    viewport: Viewport,
    view: WasmViewport,
    canvas: HTMLCanvasElement,
  ) {
    super(player);
    this.#wasm = wasm;
    this.#view = view;
    this.#canvas = canvas;
    this.#gpu = gpu;
    this.gpuTier = gpu.tier();
    this.#viewport = viewport;
    this.loadWarnings = player.loadWarnings();
    this.onInvalidate(() => viewport.invalidate());
    viewport.onResize(() => this.#refit?.());
  }

  /**
   * Draws the model in `clm` on `canvas` and frames all of it. `wasm` is the
   * initialized `@catchlight/player/wasm`, or the editor's module. Given a
   * promise of the file, it opens the GPU while that is downloaded. Until the
   * first frame is there the canvas shows what it did. Rejects when the file
   * cannot be read, or the browser has neither WebGPU nor WebGL2; the canvas
   * then takes another player, but no context of another kind.
   */
  static async create(
    wasm: PlayerModule,
    canvas: HTMLCanvasElement,
    clm: Uint8Array | ArrayBuffer | Promise<Uint8Array | ArrayBuffer>,
    { background }: PlayerOptions = {},
  ): Promise<Player> {
    // The page may have another use for its buffer at once.
    const file = "slice" in clm ? clm.slice(0) : clm;
    fitBackingStore(canvas);
    const acquiring = wasm.Gpu.acquire(canvas);
    // Told of below, once there is a file.
    acquiring.catch(() => {});
    let textures: TextureLoader | undefined;
    let model: WasmPlayer | undefined;
    try {
      const bytes = new Uint8Array(await file);
      textures = new TextureLoader(wasm, bytes);
      // Lets the browser open the GPU and compile shaders while the file is read.
      await Promise.race([acquiring, nextTask()]);
      const read = asError(() => new wasm.Player(bytes));
      model = read;
      const gpu = await acquiring;
      await textures.load(read, gpu);
      // Clears the canvas, so in one go with what asks for the first frame.
      const view = asError(() => new wasm.Viewport(gpu, read, canvas));
      const viewport = new Viewport(view, canvas, undefined, gpu.maxSize());
      if (background) setBackground(viewport, background);
      const player = new Player(wasm, read, gpu, viewport, view, canvas);
      viewport.start();
      player.frame();
      return player;
    } catch (cause) {
      textures?.dispose();
      acquiring.then((gpu) => gpu.free(), () => {});
      model?.free();
      throw cause instanceof Error ? cause : new Error(String(cause));
    }
  }

  /**
   * One picture of the model in `clm` at rest, with straight alpha, drawn
   * without a canvas on the page: a thumbnail for a list of models. Rejects
   * as [`create`] does. Every snapshot of a module draws on one device, kept
   * for the page's life, one after another.
   */
  static snapshot(
    wasm: PlayerModule,
    clm: Uint8Array | ArrayBuffer,
    options: SnapshotOptions = {},
  ): Promise<ImageData> {
    let device = snapshotDevices.get(wasm);
    if (!device) snapshotDevices.set(wasm, (device = { last: Promise.resolve() }));
    const shared = device;
    const picture = shared.last.then(() => takeSnapshot(wasm, shared, clm, options));
    shared.last = picture.then(
      () => {},
      () => {},
    );
    return picture;
  }

  get closed(): boolean {
    return this.#closed;
  }

  /** Source node and texture counts, and the total area of the encoded textures in pixels. */
  modelStats(): { nodes: number; textures: number; texels: number } {
    return this.#closed ? { nodes: 0, textures: 0, texels: 0 } : JSON.parse(this.player.modelStats());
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
   * follow it, but fits that box again, with the same options, when the
   * canvas changes shape. False, with the camera unmoved, when the model does
   * not mark the zone or nothing draws in it.
   */
  frame(zone?: string, { padding, zoom, offset, transition }: FrameOptions = {}): boolean {
    const box: Bounds | undefined =
      zone === undefined ? this.bounds() : this.zoneBounds(zone);
    if (!box) return false;
    let previous: Camera | undefined;
    const refit = (): boolean => {
      const camera = fitCamera(box, this.#viewport.size, padding);
      if (!camera) return false;
      const target = placeCamera(camera, this.#canvas.clientHeight, zoom, offset);
      // A device-pixel resize on resume can leave the framing unchanged.
      // Sending that fit again would cut a paused move to its destination.
      if (
        previous?.height === target.height &&
        previous.center[0] === target.center[0] &&
        previous.center[1] === target.center[1]
      ) return true;
      if (!previous && transition) this.#viewport.moveCamera(target, transition, "fit");
      else this.#look(target);
      previous = target;
      return true;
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

  /**
   * Pan in world space and zoom to an explicit framing, replacing any move in progress.
   * A stopped viewport holds the move until it starts again.
   */
  moveCamera(camera: Camera, transition?: CameraTransition): void {
    if (this.#closed) return;
    this.#viewport.moveCamera(camera, transition);
    this.#refit = undefined;
  }

  setBackground(background: Background): void {
    if (!this.#closed) setBackground(this.#viewport, background);
  }

  /**
   * Turns the eyes, and the head a little after them, toward `(x, y)` in CSS
   * pixels from the canvas's top-left, as `offsetX` and `offsetY` are; the
   * point may lie outside the canvas. With no point the model looks ahead
   * again. Eased, so it can be called on every pointer move, and a control
   * that has a live value is left to it.
   */
  lookAt(x?: number, y?: number): void {
    if (this.#closed) return;
    if (x === undefined || y === undefined) {
      this.player.lookAt(undefined, undefined);
    } else {
      const { clientWidth, clientHeight } = this.#canvas;
      if (!(clientWidth > 0 && clientHeight > 0)) return;
      // A frame in flight holds the viewport; the next move finds it free.
      const at = this.#view.worldAt(x / clientWidth, y / clientHeight);
      if (!at) return;
      this.player.lookAt(at[0], at[1]);
    }
    this.invalidate();
  }

  /**
   * Where a zone is drawn in the last pose, in CSS pixels from the canvas's
   * top-left as `offsetX` and `offsetY` are; it may reach outside the canvas.
   * For what the page lays over the model, such as a speech bubble by the
   * head. `undefined` when the model does not mark the zone, nothing draws in
   * it, the canvas has no box, or a frame is being drawn: keep the last one.
   */
  zoneRect(zone: string): Rect | undefined {
    const box = this.zoneBounds(zone);
    const { clientWidth, clientHeight } = this.#canvas;
    if (!box || !(clientWidth > 0 && clientHeight > 0)) return undefined;
    const [left, bottom, right, top] = box;
    const from = this.#view.canvasAt(left, top);
    const to = this.#view.canvasAt(right, bottom);
    if (!from || !to) return undefined;
    return {
      x: from[0]! * clientWidth,
      y: from[1]! * clientHeight,
      width: (to[0]! - from[0]!) * clientWidth,
      height: (to[1]! - from[1]!) * clientHeight,
    };
  }

  /**
   * The edges of every drawn part's mesh as posed now, for a page to stroke
   * over the model: `x0, y0, x1, y1` per edge in CSS pixels from the canvas's
   * top-left, the parts back to front and each edge of a part once. Edges
   * wholly off the canvas are left out. Tens of thousands for a detailed
   * model, and cheap enough to ask for every frame. Empty once disposed, on a
   * canvas with no box, and while a frame is being drawn.
   */
  meshEdges(): Float32Array {
    const { clientWidth, clientHeight } = this.#canvas;
    const edges =
      !this.#closed && clientWidth > 0 && clientHeight > 0
        ? this.player.meshEdges(this.#view)
        : undefined;
    if (!edges) return new Float32Array(0);
    for (let i = 0; i < edges.length; i += 2) {
      edges[i] = edges[i]! * clientWidth;
      edges[i + 1] = edges[i + 1]! * clientHeight;
    }
    return edges;
  }

  /**
   * The model's motion responses as posed now, a parent before the responses
   * that follow it, their points in CSS pixels from the canvas's top-left as
   * [`meshEdges`] are; a point may lie outside the canvas. Empty for a model
   * with none, once disposed, on a canvas with no box, and while a frame is
   * being drawn.
   */
  motionResponses(): MotionResponseSample[] {
    const { clientWidth, clientHeight } = this.#canvas;
    const json =
      !this.#closed && clientWidth > 0 && clientHeight > 0
        ? this.player.motionResponses(this.#view)
        : undefined;
    if (json === undefined) return [];
    const responses = JSON.parse(json) as MotionResponseSample[];
    for (const { origin, anchor } of responses) {
      for (const at of [origin, anchor]) {
        if (!at) continue;
        at[0] *= clientWidth;
        at[1] *= clientHeight;
      }
    }
    return responses;
  }

  /**
   * Makes what answers whether the model draws under a pointer. It decodes
   * the alpha of every texture first, a fraction of a second spread over
   * tasks, and keeps it until disposed: megabytes for a large model, which
   * `detail` trades against accuracy. Rejects when the player is disposed
   * before it is ready.
   */
  async hitTester(options: HitTesterOptions = {}): Promise<HitTester> {
    if (this.#closed) throw new Error("this player is disposed");
    const { threshold, spacing, detail } = resolveOptions(options);
    const wasm = new this.#wasm.HitTester(this.player, threshold, detail);
    let ready = false;
    try {
      ready = await prepare(wasm, () => this.#closed);
    } finally {
      if (!ready || this.#closed) wasm.free();
    }
    if (!ready || this.#closed) throw new Error("this player is disposed");
    const tester = new HitTester(wasm, this.#view, this.#canvas, spacing, (released) => {
      this.#testers.delete(released);
    });
    this.#testers.add(tester);
    return tester;
  }

  /**
   * The picture as last drawn, in device pixels with straight alpha. It is
   * drawn again for this without advancing anything, so it works while
   * paused. Reading the canvas itself gives a blank image outside the task
   * that drew it.
   */
  capture(): Promise<ImageData> {
    if (this.#closed) return Promise.reject(new Error("this player is disposed"));
    return this.#viewport.capture();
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
    for (const tester of [...this.#testers]) tester.dispose();
    this.#viewport.dispose();
    this.player.free();
    this.#gpu.free();
  }

  #look({ center: [x, y], height }: Camera): void {
    this.#viewport.setCamera(x, y, height);
  }
}

/** What a module's snapshots share: the device, its canvas, and the last one's end. */
interface SnapshotDevice {
  stage?: Promise<{ gpu: WasmGpu; canvas: HTMLCanvasElement }>;
  last: Promise<void>;
}

const snapshotDevices = new WeakMap<PlayerModule, SnapshotDevice>();

async function takeSnapshot(
  wasm: PlayerModule,
  device: SnapshotDevice,
  clm: Uint8Array | ArrayBuffer,
  { width, height, zone, background = "transparent", padding, zoom, offset }: SnapshotOptions,
): Promise<ImageData> {
  const model = asError(() => new wasm.Player(new Uint8Array(clm)));
  let view: WasmViewport | undefined;
  let failed = false;
  try {
    // The device's own canvas every time: on WebGL2 it is the only one the
    // device presents to, and any other is drawn no larger than it.
    device.stage ??= (async () => {
      const canvas = document.createElement("canvas");
      return { gpu: await wasm.Gpu.acquire(canvas), canvas };
    })();
    const { gpu, canvas } = await device.stage;
    const side = (asked: number | undefined): number => {
      const pixels = typeof asked === "number" && asked >= 1 ? Math.round(asked) : 512;
      return Math.min(pixels, gpu.maxSize());
    };
    const size = { width: side(width), height: side(height) };
    Object.assign(canvas, size);
    view = asError(() => new wasm.Viewport(gpu, model, canvas));
    view.resize(size.width, size.height);
    if (background === "transparent") view.setTransparent();
    else view.setBackground(...background);
    const box =
      (zone === undefined ? undefined : boundsOf(model.zoneBounds(zone))) ??
      boundsOf(model.bounds());
    const fitted = fitCamera(box, size, padding);
    if (fitted) {
      const { center, height: tall } = placeCamera(fitted, size.height, zoom, offset);
      view.setCamera(center[0], center[1], tall);
    }
    const frame = await view.readback();
    return new ImageData(new Uint8ClampedArray(frame.rgba), frame.width, frame.height);
  } catch (cause) {
    failed = true;
    throw cause instanceof Error ? cause : new Error(String(cause));
  } finally {
    view?.free();
    model.free();
    if (failed) {
      // The device may be lost, which nothing reports: the next snapshot
      // asks for another.
      const stage = device.stage;
      delete device.stage;
      stage?.then(
        ({ gpu }) => gpu.free(),
        () => {},
      );
    }
  }
}

function setBackground(viewport: Viewport, background: Background): void {
  if (background === "transparent") viewport.setTransparent();
  else viewport.setBackground(...background);
}

/** The wasm module throws strings. */
function asError<T>(make: () => T): T {
  try {
    return make();
  } catch (cause) {
    throw cause instanceof Error ? cause : new Error(String(cause));
  }
}
