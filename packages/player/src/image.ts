/** Pictures a player gives, encoded for a page to keep or send. */

/**
 * Encodes a picture, as `capture()` and `Player.snapshot()` give one, as a PNG
 * or any other type the browser can write. `quality` is 0..1, for the types
 * that take one.
 */
export async function encodeImage(
  image: ImageData,
  type = "image/png",
  quality?: number,
): Promise<Blob> {
  if (typeof OffscreenCanvas !== "undefined") {
    const canvas = new OffscreenCanvas(image.width, image.height);
    draw(canvas.getContext("2d"), image);
    return canvas.convertToBlob(quality === undefined ? { type } : { type, quality });
  }
  // Safari before 16.4 has no OffscreenCanvas.
  const canvas = document.createElement("canvas");
  canvas.width = image.width;
  canvas.height = image.height;
  draw(canvas.getContext("2d"), image);
  return new Promise((resolve, reject) => {
    canvas.toBlob(
      (blob) => {
        if (blob) resolve(blob);
        else reject(new Error(`the picture could not be encoded as ${type}`));
      },
      type,
      quality,
    );
  });
}

function draw(
  context: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D | null,
  image: ImageData,
): void {
  if (!context) throw new Error("this browser gave no 2d canvas to encode with");
  context.putImageData(image, 0, 0);
}
