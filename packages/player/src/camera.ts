/** A world-space box, Y-up: `[min_x, min_y, max_x, max_y]`. */
export type Bounds = [number, number, number, number];

export interface Size {
  width: number;
  height: number;
}

/** Frames `height` world units vertically, centred on `center`. */
export interface Camera {
  center: [number, number];
  height: number;
}

export const DEFAULT_CAMERA: Camera = { center: [0, 0], height: 2 };

/**
 * `undefined` for a missing or non-finite box, so the caller keeps its
 * camera. `padding` is a fraction of the box's extent; a box with no extent is
 * centred at the default height.
 */
export function fitCamera(
  bounds: Bounds | undefined,
  size: Size,
  padding: number = FIT_PADDING,
): Camera | undefined {
  if (!bounds) return undefined;
  const [minX, minY, maxX, maxY] = bounds;
  if (!bounds.every((value) => Number.isFinite(value))) return undefined;
  const width = maxX - minX;
  const height = maxY - minY;
  if (width < 0 || height < 0) return undefined;

  const aspect = size.width > 0 && size.height > 0 ? size.width / size.height : 1;
  const covering = Math.max(height, width / aspect);
  const framed = covering > 0 ? covering * (1 + Math.max(0, padding)) : DEFAULT_CAMERA.height;
  return { center: [(minX + maxX) / 2, (minY + maxY) / 2], height: clampHeight(framed) };
}

/**
 * `camera` with what it frames drawn `zoom` times as large, then moved
 * `offset` CSS pixels right and down on a view `viewHeight` CSS pixels tall.
 * A zoom that is not a positive number, and a view with no height, change
 * nothing.
 */
export function placeCamera(
  { center: [x, y], height }: Camera,
  viewHeight: number,
  zoom = 1,
  [right, down]: readonly [number, number] = [0, 0],
): Camera {
  const framed = clampHeight(Number.isFinite(zoom) && zoom > 0 ? height / zoom : height);
  const perPixel = viewHeight > 0 ? framed / viewHeight : 0;
  const moved = (pixels: number): number => (Number.isFinite(pixels) ? pixels * perPixel : 0);
  return { center: [x - moved(right), y + moved(down)], height: framed };
}

// Only positivity and finiteness are clamped: models span from metres to
// thousands of pixels, so no absolute range fits all.
export function clampHeight(height: number): number {
  if (!Number.isFinite(height)) return MIN_HEIGHT;
  return Math.min(MAX_HEIGHT, Math.max(MIN_HEIGHT, height));
}

const FIT_PADDING = 0.35;
const MIN_HEIGHT = 1e-6;
const MAX_HEIGHT = 1e9;
