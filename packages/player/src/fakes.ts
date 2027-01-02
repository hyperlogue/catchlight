/** Hand-written stand-ins for the wasm module, for tests. */

import { Playback } from "./playback.js";
import type { LiveInputs, Param, Playing, ShapeReader } from "./playback.js";
import type { MotionResponseSample } from "./player.js";
import type {
  PlayerModule,
  WasmGpu,
  WasmHitTester,
  WasmPlayer,
  WasmViewport,
} from "./wasm.js";

/** Reports a small limit so the clamp is testable. */
export class FakeGpu implements WasmGpu {
  freed = false;
  /** One per editor, however many canvases ask. */
  acquires = 0;
  maxSize(): number {
    return 4096;
  }
  free(): void {
    this.freed = true;
  }
  [Symbol.dispose](): void {
    this.free();
  }
  tierName = "webgpu";
  tier(): string {
    return this.tierName;
  }
  acquiredFrom: HTMLCanvasElement[] = [];
}

export class FakePlayer implements WasmPlayer {
  names = {
    clips: [] as string[],
    expressions: [] as string[],
    visemes: [] as string[],
    controls: [] as string[],
  };
  paramList: Param[] = [];
  warnings: string[] = [];
  paused = false;
  pose = new Map<string, number>();
  box: [number, number, number, number] | undefined;
  zoneBoxes = new Map<string, [number, number, number, number]>();
  freed = false;
  live: LiveInputs = { controls: {}, expressions: {}, visemes: {} };
  /** Stands still: the fake never advances a clip. */
  clip: Playing | undefined;

  constructor(_clm?: Uint8Array) {}

  modelStats(): string {
    return JSON.stringify({ nodes: 0, textures: 0, texels: 0 });
  }
  texturesToLoad(): Uint32Array {
    return new Uint32Array();
  }
  loadTexture(_gpu: WasmGpu, _index: number, _prepared?: Uint8Array): void {}
  loadWarnings(): string[] {
    return this.warnings;
  }
  clips(): string[] {
    return this.names.clips;
  }
  expressions(): string[] {
    return this.names.expressions;
  }
  visemes(): string[] {
    return this.names.visemes;
  }
  controls(): string[] {
    return this.names.controls;
  }
  params(): string {
    return JSON.stringify(this.paramList);
  }
  zones(): string[] {
    return [...this.zoneBoxes.keys()];
  }
  zoneBounds(zone: string): Float32Array | undefined {
    const box = this.zoneBoxes.get(zone);
    return box && new Float32Array(box);
  }

  setMotionPaused(paused: boolean): void {
    this.paused = paused;
  }
  motionPaused(): boolean {
    return this.paused;
  }
  motionRunning(): boolean {
    return !this.paused;
  }
  setParam(id: string, value: number): boolean {
    this.pose.set(id, value);
    return true;
  }

  setControl(name: string, value: number | undefined): void {
    setLive(this.live.controls, name, value);
  }

  setExpressionWeight(name: string, weight: number | undefined): void {
    setLive(this.live.expressions, name, weight);
  }

  setVisemeWeight(name: string, weight: number | undefined): void {
    setLive(this.live.visemes, name, weight);
  }

  clearInputs(): void {
    this.live = { controls: {}, expressions: {}, visemes: {} };
  }

  inputs(): string {
    return JSON.stringify(this.live);
  }

  /** Every sample heard since the voice started, with the last rate and reader. */
  heard: { sampleRate: number; reader?: ShapeReader | undefined; samples: number[] } | undefined;
  /** What `voiceLatency()` reports at any rate. */
  latency = 0.05;
  /** What `voice()` reports while there is a voice. */
  speaking = { level: 0, visemes: {} as Record<string, number> };

  pushVoice(samples: Float32Array, sampleRate: number, reader?: ShapeReader): void {
    this.heard = { sampleRate, reader, samples: [...(this.heard?.samples ?? []), ...samples] };
  }

  voiceLatency(_sampleRate: number): number {
    return this.latency;
  }

  lipSyncVisemes(): string[] {
    return ["ae", "iy", "uw", "ss"];
  }

  voice(): string | undefined {
    return this.heard && JSON.stringify(this.speaking);
  }

  clearVoice(): void {
    this.heard = undefined;
  }

  /** What `express` was last asked, and the names it knows are `names.expressions`. */
  expressed: [string | undefined, number, number, number | undefined] | undefined;
  express(
    name: string | undefined,
    weight: number,
    seconds: number,
    hold: number | undefined,
  ): boolean {
    if (name !== undefined && !this.names.expressions.includes(name)) return false;
    this.expressed = [name, weight, seconds, hold];
    return true;
  }

  /** The world point last looked at; `undefined` for ahead. */
  looking: [number, number] | undefined;
  lookAt(x: number | undefined, y: number | undefined): void {
    this.looking = x === undefined || y === undefined ? undefined : [x, y];
  }

  headTurn = 1;
  setHeadTurn(amount: number): void {
    this.headTurn = amount;
  }

  blinks = false;
  setBlinking(blinking: boolean): void {
    this.blinks = blinking;
  }
  blinking(): boolean {
    return this.blinks;
  }

  play(clip: string): boolean {
    if (!this.clips().includes(clip)) return false;
    this.clip = { name: clip, time: 0, frame: 0 };
    return true;
  }

  stop(): void {
    this.clip = undefined;
  }

  playing(): string | undefined {
    return this.clip && JSON.stringify(this.clip);
  }

  paramValue(id: string): number | undefined {
    return this.pose.get(id);
  }

  bounds(): Float32Array | undefined {
    return this.box ? new Float32Array(this.box) : undefined;
  }

  /** Mesh edges, `x0, y0, x1, y1` each in world units. */
  edges: number[] = [];
  meshEdges(viewport: WasmViewport): Float32Array | undefined {
    const edges = new Float32Array(this.edges.length);
    for (let i = 0; i < edges.length; i += 2) {
      const at = viewport.canvasAt(this.edges[i]!, this.edges[i + 1]!);
      if (!at) return undefined;
      edges.set(at, i);
    }
    return edges;
  }

  /** Motion responses, their points in world units. */
  responses: MotionResponseSample[] = [];
  motionResponses(viewport: WasmViewport): string | undefined {
    const drawn: MotionResponseSample[] = [];
    for (const response of this.responses) {
      const sample = { ...response };
      for (const point of ["origin", "anchor"] as const) {
        const world = response[point];
        if (!world) continue;
        const at = viewport.canvasAt(world[0], world[1]);
        if (!at) return undefined;
        sample[point] = [at[0]!, at[1]!];
      }
      drawn.push(sample);
    }
    return JSON.stringify(drawn);
  }

  free(): void {
    this.freed = true;
  }

  [Symbol.dispose](): void {
    this.free();
  }
}

export class FakeViewport implements WasmViewport {
  started = 0;
  stopped = 0;
  invalidated = 0;
  freed = 0;
  size: [number, number] | undefined;
  camera: [number, number, number] | undefined;
  frame = {
    width: 1,
    height: 1,
    rgba: new Uint8Array([0x80, 0x80, 0x80, 0xff]),
  };

  readback(): Promise<{ width: number; height: number; rgba: Uint8Array }> {
    return Promise.resolve(this.frame);
  }

  start(): void {
    this.started += 1;
  }
  stop(): void {
    this.stopped += 1;
  }
  invalidate(): void {
    this.invalidated += 1;
  }
  resize(width: number, height: number): void {
    this.size = [width, height];
  }
  move: Parameters<WasmViewport["moveCamera"]> | undefined;
  setCamera(x: number, y: number, height: number): void {
    this.move = undefined;
    this.camera = [x, y, height];
  }
  moveCamera(...args: Parameters<WasmViewport["moveCamera"]>): void {
    this.move = args;
  }
  /** Whether a frame holds the viewport, when `worldAt` answers nothing. */
  drawing = false;
  /** The canvas is 2 world units tall and wide about the camera, or about the origin. */
  worldAt(x: number, y: number): Float32Array | undefined {
    if (this.drawing) return undefined;
    const [cx, cy, height] = this.camera ?? [0, 0, 2];
    return new Float32Array([cx + (x - 0.5) * height, cy + (0.5 - y) * height]);
  }
  canvasAt(x: number, y: number): Float32Array | undefined {
    if (this.drawing) return undefined;
    const [cx, cy, height] = this.camera ?? [0, 0, 2];
    return new Float32Array([(x - cx) / height + 0.5, 0.5 - (y - cy) / height]);
  }
  background: [number, number, number] | "transparent" | undefined;
  setBackground(red: number, green: number, blue: number): void {
    this.background = [red, green, blue];
  }
  setTransparent(): void {
    this.background = "transparent";
  }
  free(): void {
    this.freed += 1;
  }
  [Symbol.dispose](): void {
    this.free();
  }
}

/** Playback over a fake, with no canvas. */
export class FakePlayback extends Playback {
  closed = false;
  readonly fake: FakePlayer;

  constructor(fake: FakePlayer = new FakePlayer()) {
    super(fake);
    this.fake = fake;
  }
}

export interface FakePlayerModule {
  module: PlayerModule;
  gpu: FakeGpu;
  players: FakePlayer[];
  viewports: FakeViewport[];
  testers: FakeHitTester[];
}

export class FakeHitTester implements WasmHitTester {
  /** How many textures there are to prepare, and which have been. */
  count = 2;
  prepared: number[] = [];
  /** What `hit` answers, and what it was last asked. */
  answer = false;
  asked: [WasmViewport, number, number, number, number, number, number] | undefined;
  freed = 0;
  constructor(
    readonly player: WasmPlayer,
    readonly threshold: number,
    readonly detail: number,
  ) {}
  textures(): number {
    return this.count;
  }
  prepare(index: number): void {
    this.prepared.push(index);
  }
  hit(
    viewport: WasmViewport,
    x: number,
    y: number,
    radiusX: number,
    radiusY: number,
    spacingX: number,
    spacingY: number,
  ): boolean {
    this.asked = [viewport, x, y, radiusX, radiusY, spacingX, spacingY];
    return this.answer;
  }
  /** What `touch` answers, as JSON, and where it was last asked. */
  touched: string | undefined;
  touchedAt: [WasmViewport, number, number] | undefined;
  touch(viewport: WasmViewport, x: number, y: number): string | undefined {
    this.touchedAt = [viewport, x, y];
    return this.touched;
  }
  free(): void {
    this.freed += 1;
  }
  [Symbol.dispose](): void {
    this.free();
  }
}

export function fakePlayerWasm(setup: (player: FakePlayer) => void = () => {}): FakePlayerModule {
  const gpu = new FakeGpu();
  const players: FakePlayer[] = [];
  const viewports: FakeViewport[] = [];
  const testers: FakeHitTester[] = [];
  return {
    gpu,
    players,
    viewports,
    testers,
    module: {
      texturePlaces: () => new Uint32Array(),
      Gpu: { acquire: () => Promise.resolve(gpu) },
      Player: class extends FakePlayer {
        constructor(clm: Uint8Array) {
          super(clm);
          setup(this);
          players.push(this);
        }
      },
      Viewport: class extends FakeViewport {
        constructor(_gpu: WasmGpu, _player: WasmPlayer, _canvas: HTMLCanvasElement) {
          super();
          viewports.push(this);
        }
      },
      HitTester: class extends FakeHitTester {
        constructor(player: WasmPlayer, threshold: number, detail: number) {
          super(player, threshold, detail);
          testers.push(this);
        }
      },
    },
  };
}

function setLive(values: Record<string, number>, name: string, value: number | undefined): void {
  if (value === undefined) delete values[name];
  else values[name] = value;
}
