import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { FakePlayback, FakePlayer, fakePlayerWasm } from "./fakes.js";
import type { ShapeReader } from "./playback.js";
import { ScenePlayer } from "./scene.js";
import { startLipSync } from "./lipsync.js";

class FakeNode {
  readonly to = new Set<FakeNode>();
  constructor(readonly context: FakeContext) {}
  connect(node: FakeNode): FakeNode {
    this.to.add(node);
    return node;
  }
  /** Throws like the browser does for a node it is not connected to. */
  disconnect(node?: FakeNode): void {
    if (node && !this.to.delete(node)) throw new DOMException("not connected", "InvalidAccessError");
    if (!node) this.to.clear();
  }
}

class FakeDelay extends FakeNode {
  readonly delayTime = { value: 0 };
}

/** Its time-domain buffer holds sample index `i` as the value `i`. */
class FakeAnalyser extends FakeNode {
  fftSize = 0;
  getFloatTimeDomainData(into: Float32Array): void {
    const end = Math.round(this.context.currentTime * this.context.sampleRate);
    for (let i = 0; i < into.length; i++) into[i] = end - into.length + i;
  }
}

class FakeContext {
  static made: FakeContext[] = [];
  /** Whether a gesture has let audio start. */
  static gesture = true;
  readonly sampleRate = 48000;
  readonly destination: FakeNode = new FakeNode(this);
  readonly analysers: FakeAnalyser[] = [];
  readonly sources: FakeNode[] = [];
  readonly delays: FakeDelay[] = [];
  currentTime = 1;
  state = FakeContext.gesture ? "running" : "suspended";
  closed = false;
  constructor() {
    FakeContext.made.push(this);
  }
  createAnalyser(): FakeAnalyser {
    const analyser = new FakeAnalyser(this);
    this.analysers.push(analyser);
    return analyser;
  }
  createDelay(_most: number): FakeDelay {
    const delay = new FakeDelay(this);
    this.delays.push(delay);
    return delay;
  }
  createMediaStreamSource(_stream: unknown): FakeNode {
    return this.#source();
  }
  createMediaElementSource(_element: unknown): FakeNode {
    return this.#source();
  }
  resume(): Promise<void> {
    if (!FakeContext.gesture) return Promise.reject(new Error("no gesture yet"));
    this.state = "running";
    return Promise.resolve();
  }
  close(): Promise<void> {
    this.closed = true;
    return Promise.resolve();
  }
  #source(): FakeNode {
    const source = new FakeNode(this);
    this.sources.push(source);
    return source;
  }
}

class FakeElement {}

class FakeStream {
  readonly stopped = [false, false];
  getTracks() {
    return this.stopped.map((_, i) => ({
      stop: () => {
        this.stopped[i] = true;
      },
    }));
  }
}

/** Animation frames run only when a test says so. */
let frames = new Map<number, () => void>();
let nextFrame = 1;
function runFrame(): void {
  const due = frames;
  frames = new Map();
  for (const callback of due.values()) callback();
}

let asked: unknown[] = [];
let microphone: FakeStream | undefined;
const saved = new Map<string, PropertyDescriptor | undefined>();
const globals: Record<string, unknown> = {
  AudioContext: FakeContext,
  AudioNode: FakeNode,
  HTMLMediaElement: FakeElement,
  requestAnimationFrame: (callback: () => void) => {
    frames.set(nextFrame, callback);
    return nextFrame++;
  },
  cancelAnimationFrame: (handle: number) => frames.delete(handle),
};

beforeEach(() => {
  FakeContext.made = [];
  FakeContext.gesture = true;
  frames = new Map();
  asked = [];
  microphone = undefined;
  for (const [name, value] of Object.entries(globals)) {
    saved.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  }
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: {
      getUserMedia: (constraints: unknown) => {
        asked.push(constraints);
        microphone = new FakeStream();
        return Promise.resolve(microphone);
      },
    },
  });
});

afterEach(() => {
  for (const [name, descriptor] of saved) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete (globalThis as Record<string, unknown>)[name];
  }
  saved.clear();
  delete (navigator as unknown as Record<string, unknown>).mediaDevices;
});

function open(): { player: FakePlayer; playback: FakePlayback } {
  const playback = new FakePlayback();
  return { player: playback.fake, playback };
}

function only<T>(items: T[]): T {
  expect(items).toHaveLength(1);
  return items[0] as T;
}

const stream = () => new FakeStream() as unknown as MediaStream;

describe("lip sync", () => {
  test("each scene actor listens to its own source and releases it on removal", async () => {
    const voices = new Map([["alice", new FakePlayer()], ["bob", new FakePlayer()]]);
    const canvas = { getBoundingClientRect: () => ({ width: 100, height: 100 }) } as HTMLCanvasElement;
    const scene = await ScenePlayer.create({
      ...fakePlayerWasm().module,
      CastPlayer: class {
        player() { return new FakePlayer(); }
        free() {}
        [Symbol.dispose]() { this.free(); }
        load() {}
        release() {}
        hasActor(id: string) { return voices.has(id); }
        voiceLatency() { return 0; }
        pushVoice(id: string, samples: Float32Array, rate: number, reader?: ShapeReader) {
          voices.get(id)!.pushVoice(samples, rate, reader);
        }
        command(request: string) {
          const [op, { id }] = only(Object.entries<{ id: string }>(JSON.parse(request)));
          const actor = voices.get(id)!;
          if (op === "voice") return actor.voice() ?? "null";
          if (op === "clear_voice") actor.clearVoice();
          if (op === "remove") voices.delete(id);
          return "null";
        }
      },
    }, canvas);
    const alice = scene.actor("alice"), bob = scene.actor("bob");
    const a = await startLipSync(alice, stream(), { reader: "formants" });
    const b = await startLipSync(bob, stream());
    voices.get("alice")!.speaking = { level: 1, visemes: { ae: 1 } };
    voices.get("bob")!.speaking = { level: 0.2, visemes: { iy: 0.2 } };
    for (const context of FakeContext.made) context.currentTime += 0.01;
    runFrame();
    expect(a.voice?.level).toBe(1);
    expect(b.voice?.level).toBe(0.2);
    expect(voices.get("alice")!.heard?.reader).toBe("formants");
    a.stop();
    expect(alice.voice()).toBeUndefined();
    expect(bob.voice()?.level).toBe(0.2);
    bob.remove();
    runFrame();
    expect(b.voice).toBeUndefined();
    expect(FakeContext.made.map(c => c.closed)).toEqual([true, true]);
    expect(frames.size).toBe(0);
    scene.dispose();
    expect(alice.closed).toBe(true);
  });

  test("each frame pushes exactly the samples rendered since the last", async () => {
    const { player, playback } = open();
    await startLipSync(playback, stream());
    const context = only(FakeContext.made);
    expect(only(context.sources).to.has(only(context.analysers))).toBe(true);

    runFrame();
    expect(player.heard).toBeUndefined();
    context.currentTime += 0.01;
    runFrame();
    context.currentTime += 0.005;
    runFrame();
    expect(player.heard?.sampleRate).toBe(48000);
    expect(player.heard?.samples).toEqual(Array.from({ length: 720 }, (_, i) => 48000 + i));
  });

  test("a frame late past the tap's reach keeps only what the tap holds", async () => {
    const { player, playback } = open();
    await startLipSync(playback, stream());
    const context = only(FakeContext.made);
    context.currentTime += 1;
    runFrame();
    expect(player.heard?.samples).toHaveLength(8192);
    expect(player.heard?.samples.at(-1)).toBe(2 * 48000 - 1);
  });

  test("stopping clears the voice and closes the context, leaving the stream alone", async () => {
    const { player, playback } = open();
    const source = new FakeStream();
    const sync = await startLipSync(playback, source as unknown as MediaStream);
    player.speaking = { level: 0.5, visemes: { uw: 0.25 } };
    only(FakeContext.made).currentTime += 0.01;
    runFrame();
    expect(sync.voice).toEqual({ level: 0.5, visemes: { uw: 0.25 } });

    sync.stop();
    expect(sync.voice).toBeUndefined();
    expect(player.heard).toBeUndefined();
    expect(frames.size).toBe(0);
    expect(only(FakeContext.made).closed).toBe(true);
    expect(source.stopped).toEqual([false, false]);
  });

  test("the chosen reader reads every push", async () => {
    const { player, playback } = open();
    await startLipSync(playback, stream(), { reader: "formants" });
    only(FakeContext.made).currentTime += 0.01;
    runFrame();
    expect(player.heard?.reader).toBe("formants");
    expect(player.heard?.samples).toHaveLength(480);
  });

  test("with no source it opens the microphone and closes it on stop", async () => {
    const { playback } = open();
    const sync = await startLipSync(playback);
    expect(asked).toEqual([
      { audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } },
    ]);
    sync.stop();
    expect(microphone?.stopped).toEqual([true, true]);
  });

  test("a failed audio graph releases the microphone and the context", async () => {
    class BrokenContext extends FakeContext {
      override createAnalyser(): never {
        throw new Error("no analyser");
      }
    }
    Object.defineProperty(globalThis, "AudioContext", { value: BrokenContext });
    await expect(startLipSync(open().playback)).rejects.toThrow("no analyser");
    expect(microphone?.stopped).toEqual([true, true]);
    expect(only(FakeContext.made).closed).toBe(true);
    expect(frames.size).toBe(0);
  });

  test("the owner may disconnect a node before stopping lip sync", async () => {
    const { playback } = open();
    const node = new FakeNode(new FakeContext());
    const sync = await startLipSync(playback, node as unknown as AudioNode);
    node.disconnect();
    sync.stop();
    expect(frames.size).toBe(0);
    expect(node.context.closed).toBe(false);
  });

  test("an element is tapped once and keeps sounding after a stop", async () => {
    const { playback } = open();
    const element = new FakeElement() as unknown as HTMLMediaElement;
    (await startLipSync(playback, element)).stop();
    const sync = await startLipSync(playback, element);
    const context = only(FakeContext.made);
    const tap = only(context.sources);
    expect(tap.to.has(context.destination)).toBe(true);
    expect(tap.to.has(context.analysers[1] as FakeAnalyser)).toBe(true);

    sync.stop();
    expect(tap.to).toEqual(new Set([context.destination]));
    expect(context.closed).toBe(false);
  });

  test("a delayed element sounds through the lip sync's latency until stop", async () => {
    const { player, playback } = open();
    const element = new FakeElement() as unknown as HTMLMediaElement;
    const sync = await startLipSync(playback, element, { delaySound: true });
    const context = only(FakeContext.made);
    const tap = only(context.sources);
    const delay = only(context.delays);
    expect(delay.delayTime.value).toBe(player.latency);
    expect(tap.to).toEqual(new Set([delay, only(context.analysers)]));
    expect(delay.to).toEqual(new Set([context.destination]));

    sync.stop();
    expect(tap.to).toEqual(new Set([context.destination]));
    expect(delay.to.size).toBe(0);
  });

  test("delayed lip syncs that overlap on one element share its delay", async () => {
    const { playback } = open();
    const element = new FakeElement() as unknown as HTMLMediaElement;
    const first = await startLipSync(playback, element, { delaySound: true });
    const second = await startLipSync(playback, element, { delaySound: true });
    const context = only(FakeContext.made);
    const tap = only(context.sources);
    const delay = only(context.delays);

    first.stop();
    expect(tap.to.has(delay)).toBe(true);
    expect(tap.to.has(context.destination)).toBe(false);
    second.stop();
    expect(tap.to).toEqual(new Set([context.destination]));
  });

  test("a node of the page's graph is heard in its own context, which is left open", async () => {
    const { player, playback } = open();
    FakeContext.gesture = false;
    const context = new FakeContext();
    const speech = new FakeNode(context);
    speech.connect(context.destination);
    const sync = await startLipSync(playback, speech as unknown as AudioNode);
    expect(FakeContext.made).toEqual([context]);
    expect(speech.to).toEqual(new Set([context.destination, only(context.analysers)]));

    FakeContext.gesture = true;
    dispatchEvent(new Event("pointerup"));
    expect(context.state).toBe("suspended");

    context.currentTime += 0.01;
    runFrame();
    expect(player.heard?.samples).toHaveLength(480);

    sync.stop();
    expect(speech.to).toEqual(new Set([context.destination]));
    expect(context.closed).toBe(false);
    expect(player.heard).toBeUndefined();
  });

  test("only an element's sound can be delayed", async () => {
    const { playback } = open();
    await expect(startLipSync(playback, stream(), { delaySound: true })).rejects.toThrow("element");
    await expect(startLipSync(playback, undefined, { delaySound: true })).rejects.toThrow("element");
    const node = new FakeNode(new FakeContext()) as unknown as AudioNode;
    FakeContext.made = [];
    await expect(startLipSync(playback, node, { delaySound: true })).rejects.toThrow("element");
    expect(asked).toEqual([]);
    expect(FakeContext.made).toEqual([]);
  });

  test("audio held for a gesture starts on the next one", async () => {
    const { playback } = open();
    FakeContext.gesture = false;
    await startLipSync(playback, stream());
    const context = only(FakeContext.made);
    expect(context.state).toBe("suspended");
    FakeContext.gesture = true;
    dispatchEvent(new Event("pointerup"));
    expect(context.state).toBe("running");
  });

  test("a gesture that cannot start audio leaves the next one to try", async () => {
    const { playback } = open();
    FakeContext.gesture = false;
    await startLipSync(playback, stream());
    const context = only(FakeContext.made);
    dispatchEvent(new Event("touchend"));
    await Promise.resolve();
    expect(context.state).toBe("suspended");
    FakeContext.gesture = true;
    dispatchEvent(new Event("click"));
    expect(context.state).toBe("running");
  });

  test("an element plays through the silent switch, and the microphone can still record", async () => {
    const session = { type: "auto" };
    const navigator = globalThis.navigator as unknown as { audioSession?: unknown };
    const had = navigator.audioSession;
    navigator.audioSession = session;
    try {
      const { playback } = open();
      (await startLipSync(playback, new FakeElement() as unknown as HTMLMediaElement)).stop();
      expect(session.type).toBe("playback");
      await startLipSync(playback);
      expect(session.type).toBe("auto");
    } finally {
      navigator.audioSession = had;
    }
  });

  test("a closed puppet stops it on the next frame", async () => {
    const { playback } = open();
    await startLipSync(playback, stream());
    playback.closed = true;
    runFrame();
    expect(frames.size).toBe(0);
    expect(only(FakeContext.made).closed).toBe(true);
  });
});
