/**
 * `@catchlight/editor-core`: web-platform glue between a Catchlight editor and
 * a UI. Everything `@catchlight/player` exports is here too.
 */

export * from "@catchlight/player";
// The protocol spells the same type.
export type { Camera } from "@catchlight/player";

export * from "./protocol.gen.js";

export { Editor, opensLayers, opensModel } from "./editor.js";
export { fileKey } from "./file-key.js";
export type { ExportedModel, ImageModel, ImageModelChange, Layers } from "./editor.js";
export { Session } from "./session.js";
export { RoomRules, sameClip, sameSide } from "./room.js";
export type * from "./room.js";
export { MeshDraft, RecordingGesture } from "./authoring.js";
export type {
  MeshDraftView,
  RecordingTarget,
  RecordProperties,
} from "./authoring.js";
export type {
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
  BackendLibrary,
  Attachment,
  ClientErrorCode,
  FailureCode,
  OkReply,
  OkReplyWithPayload,
  ProtocolErrorInfo,
  Request,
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
export { MemoryStorage, NotFoundError } from "./storage.js";
export type { Storage } from "./storage.js";
export {
  blobHash,
  clampRange,
  compareKeys,
  ConflictError,
  copyProject,
  HashMismatchError,
  IndexedDbProjectStore,
  LockedError,
  MemoryProjectStore,
  MissingBlobError,
  ProjectExistsError,
  ReadOnlyError,
} from "./project-store.js";
export type {
  BlobStat,
  ByteRange,
  Change,
  IndexedDbOpenOptions,
  LockRequests,
  ProjectRecord,
  ProjectStore,
  Query,
  Snapshot,
} from "./project-store.js";
export { ClpProjectStore } from "./clp.js";
export type { ClpModule, WasmClp } from "./clp.js";
export { runConformance } from "./project-conformance.js";
export type { ConformanceHarness } from "./project-conformance.js";
export type {
  ArtRequest,
  ArtRequests,
  ClipAt,
  ExtensionRequest,
  Needs,
  TextureRequest,
  WasmEditor,
  WasmModule,
  WasmReplica,
} from "./wasm.js";
export { IndexedDbProjectLibrary, isProjectKey, MemoryProjectLibrary } from "./project-library.js";
export type { HeldProjectStore, ProjectLibrary } from "./project-library.js";
