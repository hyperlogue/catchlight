/**
 * The canvas half of the viewport: sizing and lifecycle. The renderer owns the
 * frame loop; this side owns the element. The backing store comes from
 * `device-pixel-content-box`, because multiplying a CSS size by
 * `devicePixelRatio` rounds twice and blurs. A viewport runs only while
 * started, on screen, and the page is visible.
 */

import type { Playback, Unsubscribe } from "./playback.js";
import type { Camera, CameraTransition, Size } from "./camera.js";
import type { WasmFrame, WasmViewport } from "./wasm.js";

/**
 * Fallback backing-store ceiling: the floor of `max_texture_dimension_2d`
 * across browser tiers, used only without a device to ask. Exceeding the real
 * limit fails surface configuration and the viewport goes black silently.
 */
const FALLBACK_MAX_BACKING_STORE = 8192;

/**
 * Canvas property resolving to the current frame, for test drivers that run in
 * the page and cannot import this bundle.
 */
export const READBACK = "__catchlightReadback";

export class Viewport {
  #wasm: WasmViewport;
  #canvas: HTMLCanvasElement;
  #readback: () => Promise<WasmFrame>;
  #observer: ResizeObserver | undefined;
  #onScreen: IntersectionObserver | undefined;
  #unsubscribe: Unsubscribe | undefined;
  #size = { width: 0, height: 0 };
  #resized = new Set<(size: Size) => void>();
  #maxSize: number;
  #started = false;
  /** Assumed true until observed. */
  #visible = true;
  #pageVisible = true;
  #onPageVisibility = (): void => {
    this.#pageVisible = pageIsVisible();
    this.#sync();
  };

  constructor(
    wasm: WasmViewport,
    canvas: HTMLCanvasElement,
    playback?: Playback,
    maxSize?: number,
  ) {
    this.#wasm = wasm;
    this.#canvas = canvas;
    this.#maxSize =
      typeof maxSize === "number" && maxSize > 0 ? maxSize : FALLBACK_MAX_BACKING_STORE;
    if (playback) this.#unsubscribe = playback.onInvalidate(() => this.invalidate());
    this.#readback = (): Promise<WasmFrame> => this.readback();
    Object.defineProperty(canvas, READBACK, { value: this.#readback, configurable: true });
  }

  /** Device pixels, RGBA. For tests; redraws once and advances nothing. */
  readback(): Promise<WasmFrame> {
    return this.#wasm.readback();
  }

  /**
   * The picture as last drawn, in device pixels with straight alpha. It is
   * drawn again for this without advancing anything, so it works while
   * stopped. Reading the canvas itself gives a blank image outside the task
   * that drew it.
   */
  async capture(): Promise<ImageData> {
    const { width, height, rgba } = await this.#wasm.readback();
    return new ImageData(new Uint8ClampedArray(rgba), width, height);
  }

  /** Idempotent, and restartable after `stop` (React StrictMode remounts). */
  start(): void {
    this.#started = true;
    this.#observe();
    this.#watchVisibility();
    this.#sync();
  }

  /** The canvas and GPU state stay, so `start` resumes. */
  stop(): void {
    this.#started = false;
    this.#observer?.disconnect();
    this.#observer = undefined;
    this.#onScreen?.disconnect();
    this.#onScreen = undefined;
    globalThis.document?.removeEventListener("visibilitychange", this.#onPageVisibility);
    this.#wasm.stop();
  }

  #sync(): void {
    if (this.#started && this.#visible && this.#pageVisible) {
      this.#wasm.start();
    } else {
      this.#wasm.stop();
    }
  }

  /** Zero threshold: one visible pixel owes the user a correct picture. */
  #watchVisibility(): void {
    this.#pageVisible = pageIsVisible();
    globalThis.document?.addEventListener("visibilitychange", this.#onPageVisibility);
    if (this.#onScreen || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (!entry) return;
      this.#visible = entry.isIntersecting;
      this.#sync();
    });
    observer.observe(this.#canvas);
    this.#onScreen = observer;
  }

  /** Cheap enough to call per pointer move. */
  invalidate(): void {
    this.#wasm.invalidate();
  }

  /** Frames `height` world units vertically, centred on `(x, y)`. */
  setCamera(x: number, y: number, height: number): void {
    this.#wasm.setCamera(x, y, height);
  }

  /** A fit keeps the area shared by both framings visible throughout the move. */
  moveCamera(
    { center: [x, y], height }: Camera,
    { duration = 1.2, easing = "ease_in_out" }: CameraTransition = {},
    path: "world" | "fit" = "world",
  ): void {
    try {
      this.#wasm.moveCamera(x, y, height, duration, easing, path === "fit");
    } catch (cause) {
      throw cause instanceof Error ? cause : new Error(String(cause));
    }
  }

  /** An opaque sRGB colour, each channel 0..1. */
  setBackground(red: number, green: number, blue: number): void {
    this.#wasm.setBackground(red, green, blue);
  }

  /** Shows the page wherever the model does not draw, until `setBackground`. */
  setTransparent(): void {
    this.#wasm.setTransparent();
  }

  /** Device pixels; zero until the canvas is first measured. */
  get size(): Readonly<Size> {
    return this.#size;
  }

  onResize(listener: (size: Size) => void): Unsubscribe {
    this.#resized.add(listener);
    return () => {
      this.#resized.delete(listener);
    };
  }

  dispose(): void {
    this.#resized.clear();
    this.stop();
    this.#unsubscribe?.();
    this.#unsubscribe = undefined;
    // Before the free, and only if still ours: a host swapping models on one
    // canvas may already have installed the next viewport's hook.
    const element = this.#canvas as unknown as Record<string, unknown>;
    if (element[READBACK] === this.#readback) delete element[READBACK];
    this.#wasm.free();
  }

  #observe(): void {
    if (this.#observer) return;
    const observer = new ResizeObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (entry) this.#resize(devicePixelSize(entry, window.devicePixelRatio));
    });
    try {
      observer.observe(this.#canvas, { box: "device-pixel-content-box" });
    } catch {
      // Safari < 16.4 lacks the box; `devicePixelSize` falls back to the multiply.
      observer.observe(this.#canvas);
    }
    this.#observer = observer;
    // The observer's first report waits a frame; measure now.
    this.#resize(measured(this.#canvas));
  }

  #resize(size: { width: number; height: number }): void {
    const { width, height } = clampBackingStore(size, this.#maxSize);
    if (width === this.#size.width && height === this.#size.height) return;
    this.#size = { width, height };
    // Before reconfiguring.
    setBackingStore(this.#canvas, this.#size);
    this.#wasm.resize(width, height);
    for (const listener of [...this.#resized]) listener(this.#size);
  }
}

/**
 * Gives `canvas` the size it will be drawn at. Before a context is made on it
 * this costs nothing; later, a WebGL2 canvas waits for the GPU.
 */
export function fitBackingStore(canvas: HTMLCanvasElement): void {
  setBackingStore(canvas, clampBackingStore(measured(canvas), FALLBACK_MAX_BACKING_STORE));
}

/** Only on change, because assigning clears the canvas. */
function setBackingStore(canvas: HTMLCanvasElement, { width, height }: Size): void {
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
}

function measured(canvas: HTMLCanvasElement): Size {
  return {
    width: canvas.clientWidth * window.devicePixelRatio,
    height: canvas.clientHeight * window.devicePixelRatio,
  };
}

/** Prefers the browser-measured device pixels over `devicePixelRatio` math. */
export function devicePixelSize(
  entry: ResizeObserverEntry,
  ratio: number,
): { width: number; height: number } {
  const devicePixels = entry.devicePixelContentBoxSize?.[0];
  if (devicePixels) {
    return { width: devicePixels.inlineSize, height: devicePixels.blockSize };
  }
  const cssPixels = entry.contentBoxSize?.[0];
  if (cssPixels) {
    return {
      width: Math.round(cssPixels.inlineSize * ratio),
      height: Math.round(cssPixels.blockSize * ratio),
    };
  }
  return {
    width: Math.round(entry.contentRect.width * ratio),
    height: Math.round(entry.contentRect.height * ratio),
  };
}

/** Absent `model` counts as visible: only a provably hidden viewport stops. */
function pageIsVisible(): boolean {
  return globalThis.document?.visibilityState !== "hidden";
}

function clampBackingStore({ width, height }: Size, max: number): Size {
  const clamped = (value: number): number =>
    Number.isFinite(value) ? Math.min(max, Math.max(1, Math.round(value))) : 1;
  return { width: clamped(width), height: clamped(height) };
}
