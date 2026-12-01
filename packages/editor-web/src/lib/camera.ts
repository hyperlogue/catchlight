/**
 * Canvas pixels against world units. World space is Y-up, screen space Y-down;
 * one screen height is `camera.height` world units on both axes.
 */

import { clampHeight } from "@catchlight/player";
import type { Camera, Size } from "@catchlight/player";

export { DEFAULT_CAMERA, fitCamera } from "@catchlight/player";
export type { Bounds, Size } from "@catchlight/player";

export type Point = [number, number];
/** World units per CSS pixel. */
export function worldPerPixel(camera: Camera, size: Size): number {
  return camera.height / Math.max(size.height, 1);
}

export function worldAt(camera: Camera, size: Size, screen: Point): Point {
  const scale = worldPerPixel(camera, size);
  return [
    camera.center[0] + (screen[0] - size.width / 2) * scale,
    camera.center[1] - (screen[1] - size.height / 2) * scale,
  ];
}

/** World point to canvas CSS pixels, for placing HTML overlays. */
export function screenAt(camera: Camera, size: Size, world: Point): Point {
  const scale = worldPerPixel(camera, size);
  return [
    size.width / 2 + (world[0] - camera.center[0]) / scale,
    size.height / 2 - (world[1] - camera.center[1]) / scale,
  ];
}

/** Scales by `factor`, keeping the world point under `screen` fixed. */
export function zoomAbout(camera: Camera, size: Size, screen: Point, factor: number): Camera {
  const height = clampHeight(camera.height * factor);
  const anchor = worldAt(camera, size, screen);
  const scale = height / Math.max(size.height, 1);
  return {
    center: [
      anchor[0] - (screen[0] - size.width / 2) * scale,
      anchor[1] + (screen[1] - size.height / 2) * scale,
    ],
    height,
  };
}

/** Measured from the gesture's start, not the last move, so skipped cameras cannot drift. */
export function panTo(start: Camera, from: Point, size: Size, to: Point): Camera {
  const scale = worldPerPixel(start, size);
  return {
    center: [
      start.center[0] - (to[0] - from[0]) * scale,
      start.center[1] + (to[1] - from[1]) * scale,
    ],
    height: start.height,
  };
}

/** `deltaMode` is pixels, lines or pages; a trackpad sends many small pixel deltas. */
export function wheelNotches(deltaY: number, deltaMode: number): number {
  if (deltaMode === 1) return deltaY / LINES_PER_NOTCH;
  if (deltaMode === 2) return deltaY;
  return deltaY / PIXELS_PER_NOTCH;
}

/** Zoom-out factor per notch; `deltaY > 0` shows more world. */
export const ZOOM_PER_NOTCH = 1.1;

const LINES_PER_NOTCH = 3;
const PIXELS_PER_NOTCH = 100;
