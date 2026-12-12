/**
 * The public surface of `@catchlight/editor-core`. Only web-platform glue belongs in
 * this package; anything a native editor would also need belongs in Rust.
 */

import { isProjectKey } from "./project-library.js";
import { fileKey } from "./file-key.js";
import type {
  Command,
  ExpressionArtKind,
  ResponseBody,
  RigOptions,
  SessionId,
  SessionInfo,
} from "./protocol.gen.js";
import type { Attachment, Backend, BackendLibrary, OkReply, OkReplyWithPayload, Unsubscribe } from "./backend.js";
import { asProtocolError, expectResult, ProtocolError } from "./backend.js";
import { Session } from "./session.js";
import { joinKey, parentKey } from "./storage.js";
import { Viewport } from "@catchlight/player";
import type { WasmGpu } from "@catchlight/player";
import type { WasmModule } from "./wasm.js";

export type ExportedModel = Omit<Extract<ResponseBody, { result: "model_export" }>, "result"> & {
  readonly bytes: Uint8Array;
  readonly rev: number;
};

/** A See-through export, with any expression art drawn for it. */
export interface Layers {
  title: string;
  artwork: Attachment[];
  mouthSheet?: Uint8Array;
  closedEyes?: Uint8Array;
}

export type ImageModel = Omit<Extract<ResponseBody, { result: "image_model" }>, "result">;

/** An absent field is left as it is. */
export interface ImageModelChange {
  model?: string;
  key?: string;
  removeKey?: boolean;
}

export class Editor {
  #wasm: WasmModule;
  #backend: Backend;
  #gpu: WasmGpu | undefined;
  #acquiring: Promise<WasmGpu> | undefined;
  #sessions = new Map<SessionId, Session>();
  #adopting = new Map<SessionId, Promise<Session>>();
  #gpuListeners = new Set<() => void>();
  #closed = false;

  private constructor(wasm: WasmModule, backend: Backend) {
    this.#wasm = wasm;
    this.#backend = backend;
  }

  /**
   * Touches no GPU until the first [`attach`]. The wasm module is injected so
   * this package never forces WebAssembly into a types-only bundle.
   */
  static create(wasm: WasmModule, backend: Backend): Promise<Editor> {
    return Promise.resolve(new Editor(wasm, backend));
  }

  /** For display only; behaviour must not branch on it. */
  backendKind(): Backend["kind"] {
    return this.#backend.kind;
  }

  /** `undefined` until the first [`attach`]. For display only. */
  gpuTier(): string | undefined {
    return this.#gpu?.tier();
  }

  /** Fires once: a device is acquired once per editor and never swapped. */
  onGpuChanged(listener: () => void): Unsubscribe {
    this.#gpuListeners.add(listener);
    return () => {
      this.#gpuListeners.delete(listener);
    };
  }

  async newSession(name?: string): Promise<Session> {
    return this.#adopt(await this.#backend.send({ cmd: "session_create", name: name ?? null }));
  }

  /**
   * A read-only session showing one of `source`'s saved versions; the editor
   * answers the same session for the same version, and closes it with
   * `source`. Every edit to it is refused with `read_only`.
   */
  async openVersion(source: Session, version: number): Promise<Session> {
    return this.#adopt(await this.#backend.send({ cmd: "version_open", session: source.id, version }));
  }

  /**
   * Opens what the *editor's* store holds at `key`; page-held bytes go to
   * [`openFile`]. A `.clp` Project opens to be edited and is saved as it
   * is; one that another program or tab writes opens read-only, unless
   * `unlocked` takes the writing over. A `.clm` model opens read-only:
   * fork it to edit.
   */
  async openSession(key: string, options: { unlocked?: boolean } = {}): Promise<Session> {
    return this.#adopt(await this.#backend.send({
      cmd: "session_open", path: key, ...(options.unlocked ? { unlocked: true } : {}),
    }));
  }

  async forkSession(source: Session, name?: string): Promise<Session> {
    const reply = await this.#backend.send({
      cmd: "session_fork", session: source.id, if_rev: source.getRevision(), name: name ?? null,
    });
    const body = expectResult(reply.body, "session_fork");
    return this.#adoptId(body.session, reply.rev ?? 0);
  }

  async exportSession(session: Session): Promise<ExportedModel> {
    const rev = session.getRevision();
    const reply = await session.queryServerWith({ cmd: "model_export", if_rev: rev });
    const { format, byte_length, sha256 } = expectResult(reply.body, "model_export");
    if (!reply.payload || reply.payload.byteLength !== byte_length || reply.rev !== rev) {
      throw new ProtocolError({ code: "bad_reply", message: "model_export receipt does not match its snapshot" });
    }
    return { bytes: reply.payload, format, byte_length, sha256, rev };
  }

  /**
   * A `.clm` source is validated before the session becomes visible; it has
   * no store path until saved. A `.clp` file is copied into the tab's library.
   */
  async openFile(bytes: Uint8Array, name: string): Promise<Session> {
    if (isProjectKey(name)) return this.importProject(bytes, name);
    return this.#adopt(await this.#backend.sendWith(
      { cmd: "session_create", name: fileKey(name), source: { format: "clm" } },
      [["model", bytes]],
    ));
  }

  /** The files of a See-through export among `files`, read into memory. */
  async readLayers(files: readonly File[]): Promise<Layers> {
    const named = new Map(files.map((file) => [file.webkitRelativePath || file.name, file]));
    let found: string[];
    try {
      found = this.#wasm.seeThroughAttachments([...named.keys()]);
    } catch (cause) {
      throw asProtocolError(cause, "bad_request");
    }
    const layers: Layers = { title: "see-through", artwork: [] };
    for (let i = 0; i + 1 < found.length; i += 2) {
      const [attachment, name] = [found[i]!, found[i + 1]!];
      const bytes = await bytesOf(named.get(name)!);
      if (attachment === "mouth_sheet") layers.mouthSheet = bytes;
      else if (attachment === "closed_eyes") layers.closedEyes = bytes;
      else layers.artwork.push([attachment, bytes]);
      if (attachment === "psd") layers.title = name.replace(/\.psd$/i, "");
      if (attachment === "info") {
        const folders = name.split("/").slice(0, -1);
        layers.title = folders.filter((part) => part !== "optimized").pop() ?? layers.title;
      }
    }
    return layers;
  }

  /** Rigs `layers` into a new session, which has no store path until saved. */
  async importLayers(layers: Layers, options: RigOptions): Promise<Session> {
    const attachments = [...layers.artwork];
    if (layers.mouthSheet) attachments.push(["mouth_sheet", layers.mouthSheet]);
    if (layers.closedEyes) attachments.push(["closed_eyes", layers.closedEyes]);
    const name = fileKey(`${layers.title}.clm`);
    return this.#adopt(await this.#backend.sendWith(
      { cmd: "session_create", name, source: { format: "see_through", options } },
      attachments,
    ));
  }

  /** Draws one PNG from `layers`, which costs a paid OpenAI image edit. */
  async drawExpressionArt(art: ExpressionArtKind, layers: Layers): Promise<Uint8Array> {
    const reply = await this.#backend.sendWith({ cmd: "expression_art_draw", art }, layers.artwork);
    expectResult(reply.body, "expression_art");
    if (!reply.payload) {
      throw new ProtocolError({ code: "bad_reply", message: "the drawing came back empty" });
    }
    return reply.payload;
  }

  /** The image model that draws expression art; its API key is never told. */
  async imageModel(): Promise<ImageModel> {
    const reply = await this.#backend.send({ cmd: "image_model_get" });
    return imageModel(reply);
  }

  async setImageModel(change: ImageModelChange): Promise<ImageModel> {
    const attachments: Attachment[] = [];
    if (change.key !== undefined) {
      attachments.push(["openai_key", new TextEncoder().encode(change.key)]);
    }
    return imageModel(await this.#backend.sendWith(
      { cmd: "image_model_set", model: change.model ?? null, remove_key: change.removeKey ?? false },
      attachments,
    ));
  }

  /**
   * References resolve against the manifest's own key and attach under the
   * name the manifest spells them with.
   */
  async importManifest(key: string): Promise<Session> {
    const manifest = await this.#read(key);
    let required: string[];
    try {
      required = this.#wasm.manifestRequirements(new TextDecoder().decode(manifest));
    } catch (cause) {
      throw asProtocolError(cause, "manifest");
    }
    const attachments: Attachment[] = [["manifest", manifest]];
    for (const reference of required) {
      attachments.push([`texture:${reference}`, await this.#read(joinKey(parentKey(key), reference))]);
    }

    return this.#adopt(await this.#backend.sendWith(
      { cmd: "session_create", name: key, source: { format: "manifest" } }, attachments,
    ));
  }

  /**
   * With a `.clp` key, keeps the session in a new Project there, saved from
   * then on as it is edited. Without one, resolves once the session's
   * Project holds every edit, and rejects if it has none or the save
   * failed. Returns the Project's key.
   */
  async saveSession(session: Session, key?: string): Promise<string> {
    const body = await session.send({ cmd: "session_save", path: key ?? null });
    return expectResult(body, "saved").path;
  }

  /** Writes the session's model as a `.clm` at `key`, and returns the key. */
  async exportClm(session: Session, key: string): Promise<string> {
    const reply = await this.#backend.send({ cmd: "clm_export", session: session.id, path: key });
    return expectResult(reply.body, "saved").path;
  }

  /** Whether this editor keeps Projects in a library of the tab's own, to list and exchange. */
  get keepsProjects(): boolean {
    return this.#backend.library !== undefined;
  }

  /** The keys of the Projects in the tab's library, sorted; none where it has no library. */
  async listProjects(): Promise<string[]> {
    return (await this.#backend.library?.list()) ?? [];
  }

  /** Removes a Project from the tab's library; one that is open is refused. */
  async deleteProject(key: string): Promise<void> {
    await this.#library().delete(key);
  }

  /** Keeps a Project under a key made from `name` instead, and answers that key; one that is open is refused. */
  renameProject(key: string, name: string): Promise<string> {
    return this.#library().rename(key, name);
  }

  /** The Project under `key` as the bytes of a `.clp` file. */
  exportProject(key: string): Promise<Uint8Array> {
    return this.#library().exportClp(key);
  }

  /** Copies a `.clp` file into the tab's library under a key named for `name`, and opens it. */
  async importProject(bytes: Uint8Array, name: string): Promise<Session> {
    return this.#adopt(await this.#library().importClp(bytes, name));
  }

  #library(): BackendLibrary {
    const library = this.#backend.library;
    if (!library) {
      throw new ProtocolError({
        code: "bad_request",
        message: "this editor keeps its projects where it runs; open a project there by its path",
      });
    }
    return library;
  }

  /** Resolves once every Project this tab saves itself is saved, or has failed to. */
  async flush(): Promise<void> {
    await this.#backend.flush?.();
  }

  /**
   * `undefined` when the bytes are not in this tab: a connected editor wrote
   * the file on its own machine.
   */
  readFile(key: string): Promise<Uint8Array | undefined> {
    return this.#backend.readFile(key);
  }

  /**
   * By id, because the list names sessions this tab may never have attached.
   * A session kept in a Project is saved first and stays open if that
   * fails, unless `force`.
   */
  async closeSession(id: SessionId, options: { force?: boolean } = {}): Promise<void> {
    await this.#backend.send({
      cmd: "session_close", session: id, ...(options.force ? { force: true } : {}),
    });
    const held = this.#sessions.get(id);
    if (!held) return;
    this.#sessions.delete(id);
    held.close();
  }

  async listSessions(): Promise<SessionInfo[]> {
    const reply = await this.#backend.send({ cmd: "session_list" });
    return expectResult(reply.body, "sessions").sessions;
  }

  async attachSession(info: SessionInfo): Promise<Session> {
    const session = await (this.#sessions.get(info.session) ?? this.#adoptId(info.session, info.rev));
    if (info.warnings?.length) session.openWarnings = info.warnings;
    return session;
  }

  session(id: SessionId): Session | undefined {
    return this.#sessions.get(id);
  }

  /** Fires on open, close, edit, or save anywhere. */
  onSessionsChanged(listener: () => void): Unsubscribe {
    return this.#backend.onEvent((event) => {
      if (event.event === "sessions_changed" || event.event === "model_changed") listener();
    });
  }

  /**
   * The first call acquires the device from this canvas; on WebGL2 that is the
   * canvas it can present into. Rejects when the browser has neither WebGPU
   * nor WebGL2, with a message meant for the user.
   */
  async attach(session: Session, canvas: HTMLCanvasElement): Promise<Viewport> {
    const gpu = await this.#device(canvas);
    let view;
    try {
      view = new this.#wasm.Viewport(gpu, session.player, canvas);
    } catch (cause) {
      throw asProtocolError(cause, "bad_reply");
    }
    return new Viewport(view, canvas, session, gpu.maxSize());
  }

  #device(canvas: HTMLCanvasElement): Promise<WasmGpu> {
    if (this.#gpu) return Promise.resolve(this.#gpu);
    // Same-tick mounts share one acquisition, from the first canvas.
    this.#acquiring ??= this.#wasm.Gpu.acquire(canvas).then(
      (gpu) => {
        this.#gpu = gpu;
        // Copy: a listener may unsubscribe while being told.
        for (const listener of [...this.#gpuListeners]) listener();
        return gpu;
      },
      (cause: unknown) => {
        // Not cached: a StrictMode remount must be able to retry.
        this.#acquiring = undefined;
        throw cause;
      },
    );
    return this.#acquiring;
  }

  /** Unstable escape hatch: waits for no replica and notifies no session. */
  send(command: Command): Promise<OkReply> {
    return this.#backend.send(command);
  }

  sendWith(command: Command, attachments: readonly Attachment[] = []): Promise<OkReplyWithPayload> {
    return this.#backend.sendWith(command, attachments);
  }

  close(): void {
    if (this.#closed) return;
    this.#closed = true;
    for (const session of this.#sessions.values()) session.close();
    this.#sessions.clear();
    this.#gpu?.free();
    this.#gpu = undefined;
    this.#acquiring = undefined;
    this.#gpuListeners.clear();
    this.#backend.close();
  }

  async #read(key: string): Promise<Uint8Array> {
    const bytes = await this.#backend.readFile(key);
    if (bytes) return bytes;
    throw new ProtocolError({
      code: "io",
      message: `${key} is not in this tab's store`,
    });
  }

  async #adopt(reply: OkReply): Promise<Session> {
    const { session: id, warnings } = expectResult(reply.body, "session");
    const session = await (this.#sessions.get(id) ?? this.#adoptId(id, reply.rev ?? 0));
    if (warnings?.length) session.openWarnings = warnings;
    return session;
  }

  async #adoptId(id: SessionId, rev: number): Promise<Session> {
    const pending = this.#adopting.get(id);
    if (pending) return pending;
    // Opening and session-list notifications can attach the same model together.
    const adopting = this.#loadSession(id, rev);
    this.#adopting.set(id, adopting);
    try {
      return await adopting;
    } finally {
      this.#adopting.delete(id);
    }
  }

  async #loadSession(id: SessionId, rev: number): Promise<Session> {
    const session = new Session(this.#backend, id, new this.#wasm.Replica());
    try {
      await session.catchUp(rev);
    } catch (cause) {
      session.close();
      throw asProtocolError(cause);
    }
    this.#sessions.set(id, session);
    return session;
  }
}

/** The model among these files, if any; the rest is artwork to import. */
export function opensModel(files: readonly File[]): File | undefined {
  return files.find((file) => /\.cl[mp]$/i.test(file.name));
}

/** Whether these files look like a See-through export, rather than loose artwork. */
export function opensLayers(files: readonly File[]): boolean {
  return files.some((file) => /\.psd$/i.test(file.name) || file.name === "info.json");
}

function imageModel(reply: OkReply): ImageModel {
  const { model, key } = expectResult(reply.body, "image_model");
  return { model, key };
}

async function bytesOf(file: File): Promise<Uint8Array> {
  return new Uint8Array(await file.arrayBuffer());
}

export { fileKey };
