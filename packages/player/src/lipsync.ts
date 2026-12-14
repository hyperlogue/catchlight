/**
 * Lip sync from audio the page plays or hears. Web Audio taps the source, and
 * every animation frame hands the puppet the samples rendered since the
 * last, from which it reads the mouth.
 */

import type { Playback, ShapeReader, Voice } from "./playback.js";

/**
 * A microphone or call stream, an `<audio>` or `<video>` element, or a node
 * of the page's own audio graph, such as the gain its speech plays through.
 */
export type VoiceSource = MediaStream | HTMLMediaElement | AudioNode;

export interface LipSyncOptions {
  /** How the mouth's shapes are read; the default when unset. */
  reader?: ShapeReader;
  /**
   * Delays an element's sound by the lip sync's latency, so the mouth keeps
   * time with it instead of trailing. Only an element's sound passes through
   * here to be delayed; a stream is played elsewhere, or is a live speaker.
   */
  delaySound?: boolean;
}

export interface LipSync {
  /** What the voice gives the mouth now; `undefined` once stopped. */
  readonly voice: Voice | undefined;
  /** Stops listening. A source passed in stays the caller's and plays on. */
  stop(): void;
}

/**
 * How far back the tap can reach, in samples: a frame later than this drops
 * the oldest of them. 8192 is 170 ms at 48 kHz.
 */
const REACH = 8192;

/**
 * A media element can be given to Web Audio only once, and from then on it
 * sounds only through that graph. Each keeps its node, wired to its own
 * context's speakers, for good: directly, or through one shared delay while
 * any lip sync on it delays the sound. Lip syncs on one element overlap when
 * the next starts before the last stops.
 */
interface ElementTap {
  context: AudioContext;
  node: AudioNode;
  delay?: DelayNode | undefined;
  delaying: number;
}

const elements = new WeakMap<HTMLMediaElement, ElementTap>();

function tapElement(element: HTMLMediaElement): ElementTap {
  let tap = elements.get(element);
  if (!tap) {
    const context = new AudioContext();
    let node: MediaElementAudioSourceNode;
    try {
      node = context.createMediaElementSource(element);
    } catch (cause) {
      void context.close().catch(() => undefined);
      throw cause;
    }
    node.connect(context.destination);
    tap = { context, node, delaying: 0 };
    elements.set(element, tap);
  }
  return tap;
}

/** Routes the element's sound through a delay of `seconds`; answers how to undo it. */
function delayElement(tap: ElementTap, seconds: number): () => void {
  if (!tap.delay) {
    tap.delay = tap.context.createDelay(1);
    tap.delay.delayTime.value = seconds;
    tap.node.disconnect(tap.context.destination);
    tap.node.connect(tap.delay).connect(tap.context.destination);
  }
  tap.delaying++;
  return () => {
    if (--tap.delaying > 0 || !tap.delay) return;
    tap.node.disconnect(tap.delay);
    tap.delay.disconnect();
    tap.delay = undefined;
    tap.node.connect(tap.context.destination);
  };
}

/**
 * Events that grant user activation, which `resume` needs; on iOS Safari
 * `pointerdown` does not. A refused attempt keeps listening: the context may
 * be resumed only by a later gesture.
 */
const GESTURES = ["pointerup", "touchend", "click", "keydown"] as const;

/** Resumes `context` on gestures until it runs; answers a function that stops listening. */
function unlockOnGesture(context: AudioContext): () => void {
  if (context.state !== "suspended") return () => undefined;
  const resume = (): void => {
    void context.resume().then(
      () => {
        if (context.state === "running") stop();
      },
      () => undefined,
    );
  };
  const stop = (): void => {
    for (const gesture of GESTURES) removeEventListener(gesture, resume, true);
  };
  for (const gesture of GESTURES) addEventListener(gesture, resume, true);
  resume();
  return stop;
}

/**
 * iOS mutes Web Audio under the ringer's silent switch unless the session is
 * for playback, and an element routed through Web Audio is muted with it. A
 * microphone needs the default session, so only an element's path sets it.
 */
function hearThroughSilentMode(): void {
  const session = audioSession();
  if (session?.type === "auto") session.type = "playback";
}

/** Undoes [`hearThroughSilentMode`]: a playback session cannot record. */
function allowRecording(): void {
  const session = audioSession();
  if (session?.type === "playback") session.type = "auto";
}

function audioSession(): { type: string } | undefined {
  return (globalThis.navigator as { audioSession?: { type: string } } | undefined)?.audioSession;
}

function isElement(source: VoiceSource): source is HTMLMediaElement {
  return typeof HTMLMediaElement !== "undefined" && source instanceof HTMLMediaElement;
}

function isNode(source: VoiceSource): source is AudioNode {
  return typeof AudioNode !== "undefined" && source instanceof AudioNode;
}

/**
 * Starts the mouth following `source`, or the microphone when there is none,
 * which asks for permission. An element keeps playing through Web Audio after
 * `stop`. A node is heard in its own context, which stays the caller's to
 * resume and close, and its other connections are left as they were.
 */
export async function startLipSync(
  playback: Pick<Playback, "closed" | "pushVoice" | "clearVoice" | "voiceLatency" | "voice">,
  source?: VoiceSource,
  { reader, delaySound = false }: LipSyncOptions = {},
): Promise<LipSync> {
  let context: BaseAudioContext;
  let tap: AudioNode;
  let element: ElementTap | undefined;
  let opened: MediaStream | undefined;
  /** The context made here for a stream, which `stop` closes. */
  let made: AudioContext | undefined;
  let unlock = (): void => undefined;
  const fromElement = source !== undefined && isElement(source);
  if (delaySound && !fromElement) {
    throw new Error("delaySound needs an <audio> or <video> element");
  }
  let undelay: (() => void) | undefined;
  let analyser: AnalyserNode;
  const release = () => {
    unlock();
    undelay?.();
    for (const track of opened?.getTracks() ?? []) track.stop();
    // An element's context outlives this lip sync, and a node's is the caller's.
    void made?.close().catch(() => undefined);
  };
  try {
    if (source !== undefined && isNode(source)) {
      tap = source;
      context = source.context;
    } else if (fromElement) {
      element = tapElement(source);
      ({ context, node: tap } = element);
      hearThroughSilentMode();
      unlock = unlockOnGesture(element.context);
    } else {
      if (!source) allowRecording();
      const stream =
        source ??
        (opened = await navigator.mediaDevices.getUserMedia({
          audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true },
        }));
      made = new AudioContext();
      context = made;
      tap = made.createMediaStreamSource(stream);
      unlock = unlockOnGesture(made);
    }

    undelay =
      delaySound && element
        ? delayElement(element, playback.voiceLatency(context.sampleRate))
        : undefined;

    analyser = context.createAnalyser();
    analyser.fftSize = REACH;
    tap.connect(analyser);
  } catch (cause) {
    release();
    throw cause;
  }
  const recent = new Float32Array(REACH);
  const rendered = () => Math.round(context.currentTime * context.sampleRate);
  let heard = rendered();

  let frame = 0;
  let stopped = false;
  const stop = () => {
    if (stopped) return;
    stopped = true;
    cancelAnimationFrame(frame);
    release();
    try {
      tap.disconnect(analyser);
    } catch (cause) {
      // A caller may already have disconnected all outputs on its own node.
      if (!(cause instanceof DOMException && cause.name === "InvalidAccessError")) throw cause;
    }
    playback.clearVoice();
  };
  const listen = () => {
    if (stopped) return;
    if (playback.closed) {
      stop();
      return;
    }
    const now = rendered();
    const fresh = Math.min(now - heard, REACH);
    heard = now;
    if (fresh > 0) {
      analyser.getFloatTimeDomainData(recent);
      playback.pushVoice(recent.subarray(REACH - fresh), context.sampleRate, reader);
    }
    if (!stopped) frame = requestAnimationFrame(listen);
  };
  frame = requestAnimationFrame(listen);

  return {
    get voice() {
      return stopped ? undefined : playback.voice();
    },
    stop,
  };
}
