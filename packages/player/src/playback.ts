/** What a page does with a puppet on screen, whoever holds its model. */

import type { Bounds } from "./camera.js";
import type { WasmPlayer } from "./wasm.js";

export type Unsubscribe = () => void;

/**
 * Live inputs by name: humanoid controls, and expression and viseme weights.
 * Never written to the model.
 */
export interface LiveInputs {
  controls: Record<string, number>;
  expressions: Record<string, number>;
  visemes: Record<string, number>;
}

/**
 * How a voice's mouth shapes are read: `"fitted"`, the default, by a small
 * network fitted to synthesized speech; `"formants"` by rules on the vowel's
 * formants, with no fitted data.
 */
export type ShapeReader = "fitted" | "formants";

/** What the heard voice gives the mouth. */
export interface Voice {
  /** How loud it is, 0..1, against the room and the speaker. */
  level: number;
  /** The weight lip sync gives each viseme it plays. */
  visemes: Record<string, number>;
}

/** The clip that plays: seconds from its start, and the fractional frame. */
export interface Playing {
  name: string;
  time: number;
  frame: number;
}

export interface ExpressOptions {
  /** How strongly it shows, 0..1. 1 when unset. */
  weight?: number;
  /** Seconds it takes to ease in, and the one before it to ease out. 0.3 when unset. */
  fade?: number;
  /** Seconds it stays before easing out again by itself. It stays when unset. */
  hold?: number;
}

/** A part of the model as posed now. */
export interface PartSample {
  id: string;
  name: string;
  /** Its posed mesh's world box, Y-up; unset for a mesh with no vertices. */
  bounds?: Bounds;
  /** The nodes whose coverage clips it. */
  masks: string[];
  /** Whether the picture counts it: enabled, textured and not transparent. */
  drawn: boolean;
  /** Its depth summed with its ancestors'. */
  z: number;
  opacity: number;
}

export interface Param {
  id: string;
  name: string;
  min: number;
  max: number;
  default: number;
}

/** Poses and plays one puppet; nothing here changes its model. */
export abstract class Playback {
  /** Treat as gone once [`closed`]. */
  readonly player: WasmPlayer;
  abstract readonly closed: boolean;

  #redraw = new Set<() => void>();
  #inputs: LiveInputs | undefined;
  #voiced = false;

  constructor(player: WasmPlayer) {
    this.player = player;
  }

  /** Repaints; authors nothing. Clears the live controls mapped onto `param`. */
  setParam(param: string, value: number): boolean {
    if (this.closed) return false;
    const moved = this.player.setParam(param, value);
    this.#inputs = undefined;
    this.invalidate();
    return moved;
  }

  /** Gives a humanoid control a live value; `undefined` clears it. Authors nothing. */
  setControl(control: string, value: number | undefined): void {
    if (this.closed) return;
    this.player.setControl(control, value);
    this.#inputsChanged();
  }

  /** Gives an expression a live `weight` (0..1); `undefined` clears it. */
  setExpressionWeight(expression: string, weight: number | undefined): void {
    if (this.closed) return;
    this.player.setExpressionWeight(expression, weight);
    this.#inputsChanged();
  }

  /** Gives a viseme a live `weight` (0..1); `undefined` clears it. */
  setVisemeWeight(viseme: string, weight: number | undefined): void {
    if (this.closed) return;
    this.player.setVisemeWeight(viseme, weight);
    this.#inputsChanged();
  }

  clearInputs(): void {
    if (this.closed) return;
    this.player.clearInputs();
    this.#inputsChanged();
  }

  /**
   * Hears a mono voice's next `samples` at `sampleRate` Hz, in order and
   * without gaps, its shapes read by `reader`. The mouth follows it, its
   * visemes raised over the live ones, until `clearVoice`. A new rate or
   * reader starts it afresh. Never one of `inputs()`; authors nothing.
   */
  pushVoice(samples: Float32Array, sampleRate: number, reader?: ShapeReader): void {
    if (this.closed) return;
    this.player.pushVoice(samples, sampleRate, reader);
    // While it hears a voice the puppet keeps the views moving on its own,
    // so only the voice's start repaints.
    if (!this.#voiced) {
      this.#voiced = true;
      this.invalidate();
    }
  }

  /** How far, in seconds, the mouth runs behind a voice at `sampleRate` Hz. */
  voiceLatency(sampleRate: number): number {
    return this.closed ? 0 : this.player.voiceLatency(sampleRate);
  }

  /** The visemes a voice drives, in order; lip sync leaves every other at zero. */
  lipSyncVisemes(): readonly string[] {
    return this.closed ? [] : this.player.lipSyncVisemes();
  }

  /** What the voice gives the mouth now; `undefined` with none. */
  voice(): Voice | undefined {
    if (this.closed) return undefined;
    const voice = this.player.voice();
    return voice === undefined ? undefined : (JSON.parse(voice) as Voice);
  }

  /** Stops following the voice; the mouth returns at once. */
  clearVoice(): void {
    if (this.closed) return;
    this.player.clearVoice();
    this.#voiced = false;
    this.invalidate();
  }

  /**
   * Shows `expression`, easing into it as the one shown before eases out;
   * `undefined` eases back to no expression. It plays over the live
   * expression weights without being one of `inputs()`, and authors
   * nothing. False, with nothing changed, when the model has no expression
   * of that name.
   */
  express(
    expression: string | undefined,
    { weight = 1, fade = 0.3, hold }: ExpressOptions = {},
  ): boolean {
    if (this.closed) return false;
    const shown = this.player.express(expression, weight, fade, hold);
    // The puppet keeps the views moving until the ease has arrived.
    this.invalidate();
    return shown;
  }

  /**
   * How far the head turns after the eyes when the model looks at something,
   * against how far it turns by itself: 1 until set, 1.5 half as far again,
   * and 0 leaves the looking to the eyes. The head never passes the end of
   * its range.
   */
  setHeadTurn(amount: number): void {
    if (this.closed) return;
    this.player.setHeadTurn(amount);
    this.invalidate();
  }

  /**
   * Whether the eyes blink by themselves, at uneven intervals. Off until
   * asked for. An eye a live control holds is left to it.
   */
  setBlinking(blinking: boolean): void {
    if (this.closed) return;
    this.player.setBlinking(blinking);
    this.invalidate();
  }

  blinking(): boolean {
    return !this.closed && this.player.blinking();
  }

  /** This tab's live inputs; the same object until they change. */
  inputs(): LiveInputs {
    if (this.closed) return NO_INPUTS;
    this.#inputs ??= JSON.parse(this.player.inputs()) as LiveInputs;
    return this.#inputs;
  }

  /** Plays the model's clip named `clip` from its start; false when there is none. */
  play(clip: string): boolean {
    if (this.closed) return false;
    const started = this.player.play(clip);
    this.invalidate();
    return started;
  }

  stop(): void {
    if (this.closed) return;
    this.player.stop();
    this.invalidate();
  }

  /** Where the playing clip is after the last frame; `undefined` when none plays. */
  playing(): Playing | undefined {
    if (this.closed) return undefined;
    const playing = this.player.playing();
    return playing === undefined ? undefined : (JSON.parse(playing) as Playing);
  }

  #inputsChanged(): void {
    this.#inputs = undefined;
    this.invalidate();
  }

  paramValue(param: string): number | undefined {
    return this.closed ? undefined : this.player.paramValue(param);
  }

  /** Pauses the motion responses, such as swaying hair; a clip plays on. */
  setMotionPaused(paused: boolean): void {
    if (this.closed) return;
    this.player.setMotionPaused(paused);
    this.invalidate();
  }

  motionPaused(): boolean {
    return !this.closed && this.player.motionPaused();
  }

  /** Neither paused nor held by an editor. */
  motionRunning(): boolean {
    return !this.closed && this.player.motionRunning();
  }

  /**
   * Posed Y-up world box `[min_x, min_y, max_x, max_y]` from the last tick;
   * `undefined` before the first tick or when nothing draws.
   */
  bounds(): Bounds | undefined {
    return this.closed ? undefined : boundsOf(this.player.bounds());
  }

  /** A zone's box in the last pose; `undefined` when unmarked or undrawn. */
  zoneBounds(zone: string): Bounds | undefined {
    return this.closed ? undefined : boundsOf(this.player.zoneBounds(zone));
  }

  /**
   * Every part as posed now: the drawn ones back to front, as they are
   * layered, then the rest in the model's order.
   */
  parts(): PartSample[] {
    return this.closed ? [] : (JSON.parse(this.player.parts()) as PartSample[]);
  }

  /**
   * Leaves the colour of the parts `ids`, and of no others, out of the
   * picture; each still clips the parts it masks. Empty shows every part.
   * Authors nothing.
   */
  setHiddenParts(ids: readonly string[]): void {
    if (this.closed) return;
    this.player.setHiddenParts([...ids]);
    this.invalidate();
  }

  /** The encoded image, as the model stores it, that a part draws; `undefined` for anything else. */
  partTexture(id: string): Uint8Array | undefined {
    return this.closed ? undefined : this.player.partTexture(id);
  }

  invalidate(): void {
    for (const listener of [...this.#redraw]) listener();
  }

  onInvalidate = (listener: () => void): Unsubscribe => {
    this.#redraw.add(listener);
    return () => {
      this.#redraw.delete(listener);
    };
  };

  protected clearInvalidate(): void {
    this.#redraw.clear();
  }
}

export function boundsOf(box: Float32Array | undefined): Bounds | undefined {
  if (!box) return undefined;
  const [minX, minY, maxX, maxY] = box;
  if (minX === undefined || minY === undefined) return undefined;
  if (maxX === undefined || maxY === undefined) return undefined;
  return [minX, minY, maxX, maxY];
}

const NO_INPUTS: LiveInputs = { controls: {}, expressions: {}, visemes: {} };
