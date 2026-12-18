/** `@catchlight/player`: loads and plays a Catchlight character on a canvas. */

export { Player } from "./player.js";
export type {
  Background,
  FrameOptions,
  MotionResponseSample,
  PlayerOptions,
  Rect,
  SnapshotOptions,
} from "./player.js";
export { encodeImage } from "./image.js";
export type { HitTester, HitTesterOptions, Touch, TouchedPart } from "./hit.js";
export { Playback } from "./playback.js";
export type {
  ExpressOptions,
  LiveInputs,
  Param,
  Playing,
  ShapeReader,
  Unsubscribe,
  Voice,
} from "./playback.js";
export { startLipSync } from "./lipsync.js";
export type { LipSync, LipSyncOptions, VoiceSource } from "./lipsync.js";
export { clampHeight, DEFAULT_CAMERA, fitCamera, panTo, screenAt, wheelNotches, worldAt, worldPerPixel, zoomAbout, ZOOM_PER_NOTCH } from "./camera.js";
export type { Bounds, Camera, CameraTransition, Point, Size } from "./camera.js";
export { READBACK, Viewport, devicePixelSize } from "./viewport.js";
export type {
  PlayerModule,
  WasmFrame,
  WasmGpu,
  WasmHitTester,
  WasmOwned,
  WasmPlayer,
  WasmViewport,
} from "./wasm.js";
export { SceneActor, SceneCamera, ScenePlayer } from "./scene.js";
export type { BlurMode, LayerBinding, Placement, SceneHit, SceneInfo, SceneModel, SceneModule, SceneRecipe } from "./scene.js";
