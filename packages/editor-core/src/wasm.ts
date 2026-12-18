/**
 * The wasm module's JS surface, declared structurally so the host injects the
 * module and tests can supply a fake. Per-frame calls are typed methods, not
 * JSON, so a drag spends no `JSON.parse` per event.
 */

import type {
  Camera,
  ExpressionArtKind,
  NodeId,
  ParamId,
  TexId,
} from "./protocol.gen.js";
import type { Attachment } from "./backend.js";
import type { PlayerModule, WasmOwned, WasmPlayer } from "@catchlight/player";

/** An image edit to send: `picture` is a PNG, `size` is `<width>x<height>`. */
export interface ArtRequest {
  picture: Uint8Array;
  prompt: string;
  size: string;
}

/** A string is why that art cannot be drawn. */
export type ArtRequests = Record<ExpressionArtKind, ArtRequest | string>;

export interface WasmEditor extends WasmOwned {
  expressionArtRequests(attachments: Attachment[]): ArtRequests;
  defaultImageModel(): string;
  handle(requestJson: string): string;
  handleWith(
    requestJson: string,
    attachments: Attachment[],
  ): { reply: string; payload?: Uint8Array };
  /** Events since the last drain; Rust never calls back into JS. */
  drainEvents(): string[];
  /** Outward only: what an export wrote, until a backend drains it. */
  takeBytes(key: string): Uint8Array | undefined;
  writtenKeys(): string[];
  /** JSON of the `Query[]` to read from a store to open its Project. */
  projectQueries(): string;
  /** The hashes of the blobs to read as well, given what the queries answered. */
  projectBlobs(revision: number, records: StoredRecord[]): string[];
  /**
   * Opens the Project read from the store under `key` and returns its first
   * session. `elsewhere` set says the store could only be opened to read.
   */
  openProject(
    key: string,
    revision: number,
    records: StoredRecord[],
    blobs: Array<[hash: string, bytes: Uint8Array]>,
    elsewhere?: string,
  ): number;
  /** What the Project under `key` needs written, if anything, and no plan is out. */
  projectPlan(key: string): ProjectPlan | undefined;
  projectSaved(key: string, revision: number): void;
  projectFailed(key: string, why: string): void;
  /** The keys of the Projects some session is kept in. */
  projectKeys(): string[];
}

export type StoredRecord = [collection: string, key: string, value: Uint8Array];

/** The blobs go first, then the changes in one commit at `expected`; no bytes deletes. */
export interface ProjectPlan {
  expected: number;
  blobs: Array<[hash: string, bytes: Uint8Array]>;
  changes: Array<[collection: string, key: string, value: Uint8Array | null]>;
}

/** Only `id` is read here; the hints are for whoever decodes the bytes. */
export interface TextureRequest {
  id: TexId;
  encoding: string;
  alpha: string;
}

/** Keyed by hash too: an extension's bytes change under an unchanged key. */
export interface ExtensionRequest {
  key: string;
  hash: string;
}

/** What a structure names that the replica does not hold. */
export interface Needs {
  textures: TextureRequest[];
  /** JSON extensions are never listed: they ride inline in the structure. */
  extensions: ExtensionRequest[];
}

export interface WasmReplica extends WasmOwned {
  /** A handle to play and draw this model with; free it as well. */
  player(): WasmPlayer;
  meshDraft(node: NodeId): WasmMeshDraft;
  recordingPairs(node: NodeId, param: ParamId): string;
  recording(
    node: NodeId,
    param: ParamId,
    paramY: string | undefined,
    x: number,
    y: number,
  ): WasmRecording;
  setEditing(editing: boolean): void;
  textureImage(texture: string): ReturnType<WasmReplica["textureThumbnail"]>;
  rev(): number;

  /** JSON `Needs`. */
  needs(structure: Uint8Array): string;
  putTexture(id: TexId, bytes: Uint8Array): void;
  putExtension(key: string, bytes: Uint8Array): void;
  /**
   * Forward only: a `rev` at or below the current one returns false. Throws a
   * string on a malformed structure or a missing payload, leaving the model
   * untouched.
   */
  applyStructure(structure: Uint8Array, rev: number): boolean;
  /** In-tab handoff from the editor's own model. Returns the rev. */
  syncFromEditor(editor: WasmEditor, session: number): number;

  query(requestJson: string): string;

  /** Packed `[dx0, dy0, dx1, dy1, ...]`. */
  scratchDeform(node: NodeId, offsets: Float32Array): boolean;
  clearScratchDeform(node: NodeId): boolean;
  /**
   * Absolute values; an absent field keeps what the fold produced. Throws on a
   * vector of the wrong length or a value that is not finite.
   */
  scratchTransform(
    node: NodeId,
    translate: Float32Array | undefined,
    rotate: Float32Array | undefined,
    scale: Float32Array | undefined,
    zOrder: number | undefined,
    opacity: number | undefined,
  ): boolean;
  clearScratchTransform(node: NodeId): boolean;
  clearAllScratch(): void;

  /** 16 floats, column-major. */
  nodeWorldTransform(node: NodeId): Float32Array | undefined;
  pickNode(x: number, y: number): string | undefined;
  /** Flattened world-space pairs. */
  nodeVertices(node: NodeId): Float32Array | undefined;
  nodeLocalTransform(node: NodeId): Float32Array | undefined;
  nodeDeltaFromWorld(
    node: NodeId,
    x: number,
    y: number,
  ): Float32Array | undefined;
  textureThumbnail(texture: string):
    | {
        width: number;
        height: number;
        pixels(): Uint8Array;
        free(): void;
        [Symbol.dispose](): void;
      }
    | undefined;
  /** Result is in the parent's frame. */
  translationAfterWorldDelta(
    node: NodeId,
    dx: number,
    dy: number,
  ): Float32Array | undefined;

  /**
   * Holds a review clip, JSON as `review_clip_get` answers it, on the puppet
   * in place of posing, paused at `at` seconds. `sound` is its WAV; one that
   * does not read plays without a voice. Throws the reason it cannot play.
   */
  holdReviewClip(
    reviewJson: string,
    sound: Uint8Array | undefined,
    held: number,
    at: number,
  ): void;
  /** Throws when the model has no playable animation `name`. */
  holdAnimation(name: string, held: number, at: number): void;
  /** Gives the puppet back to posing; false when no clip was held. */
  releaseClip(): boolean;
  /** The changers below answer false when no clip is held. */
  playClipFrom(seconds: number, speed: number): boolean;
  pauseClipOn(frame: number): boolean;
  /** Pauses on the frame nearest `seconds`. */
  seekClip(seconds: number): boolean;
  /** Loops between the two while playing; with either missing it stops at the end. */
  setClipLooping(from: number | undefined, to: number | undefined): boolean;
  setClipCamera(on: boolean): boolean;
  /** JSON `ClipAt`, or `undefined` while no clip is held. */
  clipAt(): string | undefined;
}

/**
 * Where a clip held on a replica is, as the last frame or change left it.
 * Times are seconds from the clip's start, on its fixed clock.
 */
export interface ClipAt {
  /** Which hold this is, as the page numbered it. */
  held: number;
  frame: number;
  time: number;
  playing: boolean;
  /** Where the clip puts the camera, while its camera drives. */
  camera: Camera | null;
  /** The clip's own camera drives, as asked. */
  clipCamera: boolean;
  /** The time of its last frame. */
  end: number;
  /** Seconds per frame. */
  timestep: number;
  /** In frames. */
  length: number;
  hasCamera: boolean;
  hasVoice: boolean;
}

/** Releasing one never changes the model. */
export interface WasmMeshDraft extends WasmOwned {
  view(): string;
  /** The flags `view` carries, without serialising the mesh. */
  dirty(): boolean;
  canUndo(): boolean;
  canRedo(): boolean;
  finish(): string;
  vertices(): Float32Array;
  triangles(): Uint32Array;
  beginGesture(): void;
  endGesture(commit: boolean): void;
  moveVertex(index: number, x: number, y: number): void;
  translateVertices(indices: Uint32Array, dx: number, dy: number): void;
  addVertex(x: number, y: number): number;
  deleteVertices(indices: Uint32Array): void;
  toggleEdge(a: number, b: number): void;
  generateContour(spacing: number, margin: number): void;
  generateGrid(cols: number, rows: number): void;
  undo(): void;
  redo(): void;
}

export interface WasmRecording extends WasmOwned {
  posed(): string;
  patch(json: string, authoredBasis: boolean): string;
  deform(deltas: Float32Array): string;
}

export interface WasmModule extends PlayerModule {
  CatchlightEditor: new () => WasmEditor;
  /** Alternates each attachment name with the file it takes. */
  seeThroughAttachments(names: string[]): string[];
  Replica: new () => WasmReplica;
  /** The review room's rules: one JSON ask in, its JSON answer out. See `RoomRules`. */
  room(request: string): string;
}
