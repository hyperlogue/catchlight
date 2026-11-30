/** `@catchlight/core`: web-platform glue between a Catchlight editor and a UI. */

export * from "./protocol.gen.js";

export { Editor, fileKey, opensLayers, opensModel } from "./editor.js";
export type { ExportedModel, ImageModel, ImageModelChange, Layers } from "./editor.js";
export { Session } from "./session.js";
export { startLipSync } from "./lipsync.js";
export type { LipSync, LipSyncOptions, VoiceSource } from "./lipsync.js";
export { MeshDraft, RecordingGesture } from "./authoring.js";
export type {
  MeshDraftView,
  RecordingTarget,
  RecordProperties,
} from "./authoring.js";
export type {
  Playing,
  LiveInputs,
  ShapeReader,
  Voice,
  ScratchTransform,
  SessionCommand,
  SessionEditCommand,
  SessionPresenceCommand,
  SessionReplicaQueryCommand,
  SessionReviewCommand,
  SessionServerQueryCommand,
  SessionVersionCommand,
  VersionList,
} from "./session.js";
export { FeedQueue, ProtocolError } from "./backend.js";
export type {
  Backend,
  Attachment,
  ClientErrorCode,
  FailureCode,
  OkReply,
  OkReplyWithPayload,
  ProtocolErrorInfo,
  Request,
  Unsubscribe,
} from "./backend.js";
export { InTabBackend } from "./in-tab.js";
export type { InTabOptions } from "./in-tab.js";
export type { PageFetch, Settings } from "./openai.js";
export { ConnectedBackend } from "./connected.js";
export type {
  ConnectOptions,
  FetchInit,
  FetchLike,
  HttpResponse,
  SocketFactory,
  SocketLike,
} from "./connected.js";
export { MemoryStorage, NotFoundError, OpfsStorage } from "./storage.js";
export type { Storage } from "./storage.js";
export { READBACK, Viewport, devicePixelSize } from "./viewport.js";
export type {
  ArtRequest,
  ArtRequests,
  ExtensionRequest,
  Needs,
  TextureRequest,
  WasmEditor,
  WasmFrame,
  WasmGpu,
  WasmModule,
  WasmOwned,
  WasmReplica,
  WasmViewport,
} from "./wasm.js";
