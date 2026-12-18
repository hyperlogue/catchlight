import type { Camera, CameraTransition } from "./camera.js";
import type { Playing, ShapeReader, Voice } from "./playback.js";
import { Viewport } from "./viewport.js";
import type { PlayerModule, WasmGpu, WasmOwned, WasmPlayer } from "./wasm.js";

type XY = [number, number];
type Bytes = Uint8Array | ArrayBuffer;
export type BlurMode = "gaussian" | "disk";
export type LayerBinding =
  | { node: string; zone?: never; layer: string }
  | { zone: string; node?: never; layer: string };
export type Placement = (
  | { castSlot: string; layer?: never; before?: never }
  | { layer: string; before?: string; castSlot?: never }
) & {
  id?: string;
  character?: string;
  position?: XY;
  height?: number;
  anchor?: "origin" | "center" | "bottom_center" | XY | { landmark: string; fallback: XY };
  flipX?: boolean;
  defaultBindings?: { zone: string; layer: string }[];
  bindings?: LayerBinding[];
  enabled?: Record<string, boolean>;
};
export interface SceneHit { owner: string; layer: string; node: string }
export interface SceneRecipe {
  version: 1;
  assets: Record<string, string>;
  scene: string;
  placements?: { id: string; model: string; [field: string]: unknown }[];
  shot?: Record<string, unknown>;
  enabled?: Record<string, boolean>;
  cleared?: string[];
}
export interface SceneInfo {
  camera: Camera & { dolly: number; focus_depth: number; defocus_strength: number; parallax: number; observer: XY };
  layout: {
    reference_height: number;
    planes: {
      id: string;
      depth: number;
      parallax_depth?: number;
      blur_scale?: number;
      layers: { id: string; items: { id: string; cast_slot?: { name: string } }[] }[];
    }[];
  };
  warnings: string[];
  order: { owner: string; layer: string; blend_mode: string; instance: number }[];
  cast: Omit<SceneRecipe, "assets" | "version">;
}
interface WasmCast extends WasmOwned {
  player(): WasmPlayer;
  load(key: string, bytes: Uint8Array): void;
  release(key: string): void;
  command(request: string, width: number, height: number): string;
  hasActor(id: string): boolean;
  voiceLatency(rate: number): number;
  pushVoice(id: string, samples: Float32Array, rate: number, reader?: ShapeReader): void;
}
export interface SceneModule extends PlayerModule {
  CastPlayer: new () => WasmCast;
}

type Command = <T = void>(op: string, args?: object) => T;
const move = (t?: CameraTransition) => ({
  duration: t?.duration ?? 1.2, easing: t?.easing ?? "ease_in_out",
});

export class SceneCamera {
  constructor(private readonly command: Command) {}
  get current(): SceneInfo["camera"] { return this.command("get_camera"); }
  set(values: Partial<SceneInfo["camera"]>): void {
    this.command("camera", { camera: { ...this.current, ...values } });
  }
  get observer(): XY { return this.current.observer; }
  set observer(value: XY) { this.set({ observer: value }); }
  /** Fractional magnification at depth zero. Positive moves forward, values must exceed -1. */
  get dolly(): number { return this.current.dolly; }
  set dolly(value: number) { this.set({ dolly: value }); }
  get parallax(): number { return this.current.parallax; }
  set parallax(value: number) { this.set({ parallax: value }); }
  get focusDepth(): number { return this.current.focus_depth; }
  set focusDepth(value: number) { this.set({ focus_depth: value }); }
  get defocusStrength(): number { return this.current.defocus_strength; }
  set defocusStrength(value: number) { this.set({ defocus_strength: value }); }
  moveTo(target: (Camera & { dolly?: number }) | { dolly: number }, transition?: CameraTransition): void {
    const { center, height } = "height" in target ? target : this.current;
    this.command("move", { center, height, dolly: target.dolly, ...move(transition) });
  }
  frame(ids: string[] = [], options: { zone?: string; transition?: CameraTransition } = {}): boolean {
    return this.command("frame", { ids, zone: options.zone, ...move(options.transition ?? { duration: 0 }) });
  }
  pause(paused = true): void { this.command("pause", { paused }); }
  seek(seconds: number): void { this.command("seek", { seconds }); }
}

export class SceneActor {
  constructor(
    readonly id: string,
    private readonly command: Command,
    private readonly audio: {
      closed(): boolean;
      latency(rate: number): number;
      push(samples: Float32Array, rate: number, reader?: ShapeReader): void;
    },
  ) {}
  get closed(): boolean { return this.audio.closed(); }
  clips(): string[] { return this.command("clips", { id: this.id }); }
  playing(): Playing | undefined { return this.command<Playing | null>("playing", { id: this.id }) ?? undefined; }
  play(clip: string): boolean { return this.command("play", { id: this.id, clip }); }
  stop(): void { this.command("stop", { id: this.id }); }
  setControl(name: string, value?: number): void { this.command("control", { id: this.id, name, value }); }
  setParam(param: string, value: number): boolean { return this.command("param", { id: this.id, param, value }); }
  setExpressionWeight(name: string, value?: number): void { this.command("expression", { id: this.id, name, value }); }
  /** A live mouth shape, e.g. from a baked performance. Omit value to clear it. */
  setVisemeWeight(name: string, value?: number): void { this.command("viseme", { id: this.id, name, value }); }
  setEnabled(node: string, enabled?: boolean): void { this.command("enable", { id: this.id, node, enabled }); }
  /** Feed this actor mono samples directly or use startLipSync(actor, source). */
  pushVoice(samples: Float32Array, sampleRate: number, reader?: ShapeReader): void {
    this.audio.push(samples, sampleRate, reader);
  }
  voiceLatency(sampleRate: number): number { return this.closed ? 0 : this.audio.latency(sampleRate); }
  voice(): Voice | undefined {
    return this.closed ? undefined : this.command<Voice | null>("voice", { id: this.id }) ?? undefined;
  }
  /** Release this actor's voice while its clip and live mouth shapes continue. */
  clearVoice(): void {
    if (!this.closed) this.command("clear_voice", { id: this.id });
  }
  lookAt(point?: XY): void { this.command("look", { id: this.id, point }); }
  async bindLayer(binding: LayerBinding): Promise<void> {
    this.command("bind", { id: this.id, binding, remove: false });
  }
  async unbindLayer(key: { node: string } | { zone: string }): Promise<void> {
    this.command("bind", { id: this.id, binding: { ...key, layer: "" }, remove: true });
  }
  remove(): void { this.command("remove", { id: this.id }); }
}

export interface SceneModel { readonly key: string; dispose(): void }
function bytes(data: Bytes): Uint8Array { return data instanceof Uint8Array ? data : new Uint8Array(data); }

/** One canvas, shared device resources, and independently playable placements. */
export class ScenePlayer {
  readonly camera: SceneCamera;
  readonly viewport: Viewport;
  #serial = 0;
  #disposed = false;
  #keys = new Set<SceneModel>();
  #assets: string[] = [];
  #installed = false;
  #blurMode: BlurMode = "gaussian";
  private constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly gpu: WasmGpu,
    private readonly cast: WasmCast,
    viewport: Viewport,
  ) {
    this.viewport = viewport;
    this.camera = new SceneCamera(this.#command);
  }
  static async create(wasm: SceneModule, canvas: HTMLCanvasElement): Promise<ScenePlayer> {
    const gpu = await wasm.Gpu.acquire(canvas);
    const cast = new wasm.CastPlayer();
    const player = cast.player();
    try {
      const viewport = new Viewport(new wasm.Viewport(gpu, player, canvas), canvas, undefined, gpu.maxSize());
      return new ScenePlayer(canvas, gpu, cast, viewport);
    } catch (error) {
      cast.free();
      gpu.free();
      throw error;
    } finally { player.free(); }
  }
  get tier(): string { return this.gpu.tier(); }
  #command: Command = <T>(op: string, args: object = {}): T => {
    if (this.#disposed) throw new Error("Scene player closed");
    const request = JSON.stringify({ op, ...args }, (_, v: unknown) => {
      if (typeof v === "number" && !Number.isFinite(v)) throw new Error("Nonfinite scene input");
      return v;
    });
    const { width, height } = this.canvas.getBoundingClientRect();
    const output = this.cast.command(request, width || this.canvas.width, height || this.canvas.height);
    if (!["info", "get_camera", "pick", "coordinates", "occupancy", "clips", "playing", "voice"].includes(op)) this.viewport.invalidate();
    return JSON.parse(output) as T;
  };
  /** Per-player filter, retained across scenes. Disk uses a circular aperture and costs more than Gaussian. */
  get blurMode(): BlurMode { return this.#blurMode; }
  set blurMode(mode: BlurMode) {
    if (mode !== "gaussian" && mode !== "disk") throw new Error("Unknown scene blur mode");
    if (this.#disposed) throw new Error("Scene player closed");
    if (this.#installed) this.#command("blur_mode", { disk: mode === "disk" });
    this.#blurMode = mode;
  }
  get info(): SceneInfo { return this.#command("info"); }
  get castSlots(): { id: string; name: string; layer: string }[] {
    return this.info.layout.planes.flatMap(p => p.layers.flatMap(l =>
      l.items.flatMap(i => i.cast_slot ? [{ id: i.id, name: i.cast_slot.name, layer: l.id }] : [])));
  }
  occupancy(id: string): "external" | "embedded" | "empty" { return this.#command("occupancy", { id }); }
  loadModel(data: Bytes): SceneModel {
    const key = "model-" + ++this.#serial;
    this.cast.load(key, bytes(data));
    const handle = { key, dispose: () => {
      if (!this.#keys.has(handle)) return;
      if (this.#installed) {
        const cast = this.info.cast;
        if (cast.scene === key || cast.placements?.some(p => p.model === key)) throw new Error("Model is in use");
      }
      this.cast.release(key);
      this.#keys.delete(handle);
    } };
    this.#keys.add(handle);
    return handle;
  }
  async setScene(data: Bytes): Promise<this> {
    const key = "scene-" + ++this.#serial;
    return this.setRecipe({ version: 1, scene: key, assets: { [key]: key } }, () => data);
  }
  /** Resolve an asset to CLM bytes or reuse a retained model on this device. */
  async setRecipe(
    recipe: SceneRecipe,
    resolve: (file: string, key: string) => Bytes | SceneModel | Promise<Bytes | SceneModel>,
    options: { previewStaleBindings?: boolean } = {},
  ): Promise<this> {
    if (recipe.version !== 1) throw new Error("Unsupported recipe version");
    const keys = new Map<string, string>();
    const owned: string[] = [];
    const lookup = (id: string): string => {
      const key = keys.get(id);
      if (!key) throw new Error("Missing scene asset " + id);
      return key;
    };
    try {
      for (const [id, file] of Object.entries(recipe.assets)) {
        const asset = await resolve(file, id);
        if (this.#disposed) throw new Error("Scene player closed");
        if ("key" in asset) {
          if (!this.#keys.has(asset)) throw new Error("Unknown model on this player");
          keys.set(id, asset.key);
        } else {
          const key = "asset-" + ++this.#serial;
          this.cast.load(key, bytes(asset));
          owned.push(key);
          keys.set(id, key);
        }
      }
      const placements = recipe.placements?.map(p => ({ ...p, model: lookup(p.model) })) ?? [];
      this.#command("install", { preview: options.previewStaleBindings, cast: {
        scene: lookup(recipe.scene), placements, shot: recipe.shot, enabled: recipe.enabled, cleared: recipe.cleared,
      } });
    } catch (e) {
      if (!this.#disposed) for (const key of owned) this.cast.release(key);
      throw e;
    }
    for (const old of this.#assets) this.cast.release(old);
    this.#assets = owned;
    if (!this.#installed && this.#blurMode === "disk") this.#command("blur_mode", { disk: true });
    this.#installed = true;
    this.viewport.start();
    return this;
  }
  /** The empty ID controls the shared scene timeline, including embedded art. */
  actor(id = ""): SceneActor {
    return new SceneActor(id, this.#command, {
      closed: () => this.#disposed || !this.cast.hasActor(id),
      latency: rate => this.cast.voiceLatency(rate),
      push: (samples, rate, reader) => {
        if (this.#disposed) return;
        this.cast.pushVoice(id, samples, rate, reader);
        this.viewport.invalidate();
      },
    });
  }
  async place(model: SceneModel, options: Placement): Promise<SceneActor> {
    if (!this.#keys.has(model)) throw new Error("Unknown model on this player");
    const { id = "actor-" + ++this.#serial, castSlot, flipX, defaultBindings, ...rest } = options;
    this.#command("place", { id, model: model.key, placement: {
      ...rest, cast_slot: castSlot, flip_x: flipX, default_bindings: defaultBindings,
    } });
    return this.actor(id);
  }
  async clearCastSlot(id: string): Promise<void> { this.#command("slot", { id, reset: false }); }
  async resetCastSlot(id: string): Promise<void> { this.#command("slot", { id, reset: true }); }
  /** Positions are CSS pixels relative to the top left of the canvas. */
  pick(point: XY): SceneHit | null { return this.#command("pick", { point }); }
  worldAt(point: XY, plane?: string): XY { return this.#command("coordinates", { point, plane, inverse: true }); }
  canvasAt(point: XY, plane?: string): XY { return this.#command("coordinates", { point, plane, inverse: false }); }
  /** Releases the canvas's WebGL2 context. Switch scenes with setScene or setRecipe to keep using it. */
  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#keys.clear();
    this.viewport.dispose();
    this.cast.free();
    this.gpu.free();
  }
}
