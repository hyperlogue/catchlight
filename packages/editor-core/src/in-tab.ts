/**
 * The editor inside this tab, behind the same [`Backend`] seam so it can move
 * into a Worker untouched. Events are dispatched before `send` resolves, so a
 * `Session`'s bounded wait never fires here.
 */

import type { Command, Event, SessionInfo } from "./protocol.gen.js";
import type {
  Attachment,
  Backend,
  BackendLibrary,
  OkReply,
  OkReplyWithPayload,
  Request,
  Unsubscribe,
} from "./backend.js";
import { fileKey } from "./file-key.js";
import {
  asProtocolError,
  FeedQueue,
  ProtocolError,
  readReply,
  refuseIfItCarriesBytes,
} from "./backend.js";
import type { PageFetch, Settings } from "./openai.js";
import { OpenAi, pageSettings } from "./openai.js";
import { IndexedDbProjectLibrary, isProjectKey, MemoryProjectLibrary } from "./project-library.js";
import type { HeldProjectStore, ProjectLibrary } from "./project-library.js";
import { ClpProjectStore } from "./clp.js";
import type { ClpModule } from "./clp.js";
import { copyProject, LockedError, ProjectExistsError } from "./project-store.js";
import type { Change, ProjectStore, Query } from "./project-store.js";
import type { Storage } from "./storage.js";
import type { ArtRequests, StoredRecord, WasmEditor, WasmReplica } from "./wasm.js";

export interface InTabOptions {
  /** Where the image model and its API key are kept; `localStorage` by default. */
  settings?: Settings;
  fetch?: PageFetch;
  /** Where Projects are kept: IndexedDB by default, or the page's memory without it. */
  projects?: ProjectLibrary;
  /** How long after an edit its Project is saved, and how long at most while edits keep coming. */
  saveAfter?: { quietMs: number; longestMs: number };
  /** Loads the module that reads and writes `.clp` files; without it they cannot be exchanged. */
  clp?: () => Promise<ClpModule>;
}

/** A Project some session is kept in, and its store, held to write. */
interface Kept {
  store: HeldProjectStore;
  /** The save under way and those queued behind it. */
  saving: Promise<void>;
}

export class InTabBackend implements Backend {
  readonly kind = "in-tab";

  #editor: WasmEditor | undefined;
  #storage: Storage;
  #listeners = new Set<(event: Event) => void>();
  #feeds = new FeedQueue();
  #nextId = 1;
  #openai: OpenAi;
  #prepared: { artwork: readonly Attachment[]; requests: ArtRequests } | undefined;
  #library: ProjectLibrary;
  #kept = new Map<string, Kept>();
  #saveAfter: { quietMs: number; longestMs: number };
  #saveTimer: ReturnType<typeof setTimeout> | undefined;
  /** When the edits now waiting for a save began. */
  #unsavedSince: number | undefined;
  /**
   * Sessions made here that no Project holds yet: each is kept in the
   * library from its first edit, under a name made from its title.
   */
  #unkept = new Map<number, { rev: number; problem: string } | undefined>();
  #keeping: Promise<void> | undefined;
  #clp: (() => Promise<ClpModule>) | undefined;

  /** Takes ownership of `editor`: [`close`] frees it. */
  constructor(editor: WasmEditor, storage: Storage, options: InTabOptions = {}) {
    this.#editor = editor;
    this.#storage = storage;
    this.#library =
      options.projects ??
      (typeof indexedDB === "undefined" ? new MemoryProjectLibrary() : new IndexedDbProjectLibrary());
    this.#saveAfter = options.saveAfter ?? { quietMs: 200, longestMs: 1000 };
    this.#clp = options.clp;
    this.#openai = new OpenAi(
      editor.defaultImageModel(),
      options.settings ?? pageSettings(),
      options.fetch ?? ((url, init) => fetch(url, init)),
    );
  }

  async send(command: Command): Promise<OkReply> {
    refuseIfItCarriesBytes(command);
    return this.sendWith(command, []);
  }

  async sendWith(
    command: Command,
    attachments: readonly Attachment[],
  ): Promise<OkReplyWithPayload> {
    if (command.cmd === "image_model_get") return this.#openai.status();
    if (command.cmd === "image_model_set") return this.#openai.change(command, attachments);
    if (command.cmd === "expression_art_draw") return this.#draw(command.art, attachments);
    if (rigs(command)) await painted();
    // A session being given its place answers as kept nowhere until it has one.
    while (this.#keeping) await this.#keeping;
    if (command.cmd === "session_open" && isProjectKey(command.path)) {
      return this.#openProject(command.path, command.unlocked ?? false);
    }
    // The editor only says whether its Projects are saved: saving them is this tab's.
    if (command.cmd === "session_close" || (command.cmd === "session_save" && !command.path)) {
      if (this.#unkept.get(command.session) && !(command.cmd === "session_close" && command.force)) {
        await this.#keep(this.#live(), command.session);
        const failure = this.#unkept.get(command.session);
        if (failure) throw new ProtocolError({ code: "io", message: failure.problem });
      }
      await this.flush();
    }
    if (command.cmd === "session_save" && command.path && isProjectKey(command.path)) {
      if (!this.#kept.has(command.path)) {
        this.#live();
        let store: HeldProjectStore;
        try {
          store = await this.#library.create(command.path);
        } catch (cause) {
          const message = cause instanceof Error ? cause.message : String(cause);
          throw new ProtocolError({ code: "io", message: `could not keep ${command.path}: ${message}` });
        }
        return this.#place(command.session, command.path, store, attachments);
      }
      await this.#save(command.path);
    }

    const editor = this.#live();
    const written = writesBytes(command) ? new Set(editor.writtenKeys()) : undefined;
    const request: Request = { id: this.#nextId++, ...command };

    let answer: { reply: string; payload?: Uint8Array };
    try {
      answer = editor.handleWith(JSON.stringify(request), [...attachments]);
    } catch (cause) {
      throw asProtocolError(cause, "bad_reply");
    }

    // Dispatch first: a caller about to wait on a revision needs this feed in flight.
    this.#dispatch(editor);

    const reply = readReply(answer.reply, command.cmd);
    // A clean session can still prepare a project migration on explicit save.
    if (command.cmd === "session_save" && reply.body.result === "saved") {
      await this.#finishSave(reply.body.path);
    }
    if (reply.body.result === "sessions") {
      for (const info of reply.body.sessions) {
        const failure = this.#unkept.get(info.session);
        if (failure) info.save_problem = failure.problem;
      }
    }
    if (written) await this.#drainBytes(editor, written, reply);
    const made = reply.body.result === "session" || reply.body.result === "session_fork";
    if (made && (command.cmd === "session_create" || command.cmd === "session_fork")) {
      this.#unkept.set((reply.body as { session: number }).session, undefined);
    }
    if (this.#unkept.size > 0) await this.#keep(editor);
    this.#release(editor);
    if (this.#kept.size > 0) this.#saveSoon();
    return answer.payload === undefined ? reply : { ...reply, payload: answer.payload };
  }

  #keep(editor: WasmEditor, retry?: number): Promise<void> {
    // A listener may have started placement while the edit dispatched its events.
    if (this.#keeping) return this.#keeping;
    this.#keeping = this.#keepWhatWasEdited(editor, retry).finally(() => {
      this.#keeping = undefined;
    });
    return this.#keeping;
  }

  /** Give each new session a place on its first edit. Retry on another edit or an explicit save. */
  async #keepWhatWasEdited(editor: WasmEditor, retry?: number): Promise<void> {
    const open = new Map(this.#sessions(editor).map((info) => [info.session, info]));
    for (const [session, failure] of [...this.#unkept]) {
      const info = open.get(session);
      if (!info || info.file || info.read_only || info.viewing) {
        this.#unkept.delete(session);
        continue;
      }
      if (!info.dirty || (failure?.rev === info.rev && session !== retry)) continue;
      try {
        const { key, store } = await this.#reserve(info.title);
        await this.#place(session, key, store, []);
      } catch (cause) {
        // After placement the Project itself reports and retries a failed commit.
        if (!this.#unkept.has(session)) continue;
        const problem = cause instanceof Error ? cause.message : String(cause);
        this.#unkept.set(session, { rev: info.rev, problem });
        for (const listener of [...this.#listeners]) listener({ event: "sessions_changed" });
      }
    }
  }

  #sessions(editor: WasmEditor): SessionInfo[] {
    const request = { id: this.#nextId++, cmd: "session_list" };
    const listed = readReply(editor.handle(JSON.stringify(request)), "session_list");
    return listed.body.result === "sessions" ? listed.body.sessions : [];
  }

  async #reserve(title: string): Promise<{ key: string; store: HeldProjectStore }> {
    const base = fileKey(title).replace(/\.cl[mp]$/i, "") || "untitled";
    const taken = new Set(await this.#library.list());
    for (let nth = 1; ; nth += 1) {
      const key = nth === 1 ? `${base}.clp` : `${base}-${nth}.clp`;
      if (taken.has(key) || this.#kept.has(key)) continue;
      try {
        return { key, store: await this.#library.create(key) };
      } catch (cause) {
        // Another tab may have taken the same name after we listed the library.
        if (!(cause instanceof ProjectExistsError)) throw cause;
      }
    }
  }

  readonly library: BackendLibrary = {
    list: () => {
      this.#live();
      return this.#library.list();
    },
    delete: (key) => this.#deleteProject(key),
    rename: (key, name) => this.#renameProject(key, name),
    exportClp: (key) => this.#exportClp(key),
    importClp: (bytes, name) => this.#importClp(bytes, name),
  };

  /** Removes a Project no session here is kept in. */
  async #deleteProject(key: string): Promise<void> {
    (await this.#closedProject(key, "deleting")).close();
    await this.#library.delete(key);
  }

  async #renameProject(key: string, name: string): Promise<string> {
    const from = await this.#closedProject(key, "renaming");
    let to: string;
    try {
      to = await this.#copyIntoLibrary(from, name);
    } catch (cause) {
      throw asProtocolError(cause, "io");
    } finally {
      from.close();
    }
    await this.#library.delete(key);
    return to;
  }

  /**
   * A Project no session here is kept in, held to write so that no other
   * tab has it open while it is removed.
   */
  async #closedProject(key: string, doing: string): Promise<HeldProjectStore> {
    this.#live();
    if (this.#kept.has(key)) {
      throw new ProtocolError({ code: "bad_request", message: `${key} is open; close it before ${doing} it` });
    }
    try {
      // Opening a key makes a store under it.
      if (!(await this.#library.list()).includes(key)) {
        throw new ProtocolError({ code: "bad_request", message: `no project is kept as ${key}` });
      }
      return await this.#library.open(key, "write");
    } catch (cause) {
      throw asProtocolError(cause, "io");
    }
  }

  /** The Project under `key` as the bytes of a `.clp` file. */
  async #exportClp(key: string): Promise<Uint8Array> {
    const module = await this.#clpModule();
    await this.#save(key);
    const unsaved = this.#sessions(this.#live()).find((info) => info.file === key && info.dirty && !info.read_only);
    if (unsaved) {
      const reason = unsaved.save_problem || "changes are still pending";
      throw new ProtocolError({
        code: "io",
        message: `Could not save ${key} (${reason}). Keep this tab open and retry the download.`,
      });
    }
    const kept = this.#kept.get(key);
    if (!kept && !(await this.#library.list()).includes(key)) {
      throw new ProtocolError({ code: "bad_request", message: `no project is kept as ${key}` });
    }
    const from = kept?.store ?? (await this.#library.open(key, "read"));
    const file = ClpProjectStore.empty(module);
    try {
      await copyProject(from, file);
      return file.toBytes();
    } catch (cause) {
      throw asProtocolError(cause, "io");
    } finally {
      file.close();
      if (!kept) from.close();
    }
  }

  /** Copies a `.clp` file into the library under a key named for `name`, and opens it. */
  async #importClp(bytes: Uint8Array, name: string): Promise<OkReply> {
    const module = await this.#clpModule();
    let key: string;
    try {
      const file = ClpProjectStore.fromBytes(module, bytes);
      try {
        key = await this.#copyIntoLibrary(file, name);
      } finally {
        file.close();
      }
    } catch (cause) {
      throw asProtocolError(cause, "io");
    }
    try {
      return await this.#openProject(key, false);
    } catch (cause) {
      await this.#library.delete(key).catch(() => undefined);
      throw cause;
    }
  }

  async #copyIntoLibrary(from: ProjectStore, name: string): Promise<string> {
    const { key, store } = await this.#reserve(name);
    try {
      await copyProject(from, store);
    } catch (cause) {
      store.close();
      await this.#library.delete(key).catch(() => undefined);
      throw cause;
    }
    store.close();
    return key;
  }

  async #clpModule(): Promise<ClpModule> {
    this.#live();
    if (!this.#clp) {
      throw new ProtocolError({ code: "bad_request", message: "this editor was not given a way to read .clp files" });
    }
    try {
      return await this.#clp();
    } catch (cause) {
      throw asProtocolError(cause, "io");
    }
  }

  /**
   * Saves every Project that has edits its store lacks, and resolves once
   * each is saved or has failed; a failure is told in the session list.
   */
  async flush(): Promise<void> {
    clearTimeout(this.#saveTimer);
    this.#saveTimer = undefined;
    this.#unsavedSince = undefined;
    await Promise.all([...this.#kept.keys()].map((key) => this.#save(key)));
  }

  #saveSoon(): void {
    const now = Date.now();
    this.#unsavedSince ??= now;
    const due = Math.min(now + this.#saveAfter.quietMs, this.#unsavedSince + this.#saveAfter.longestMs);
    clearTimeout(this.#saveTimer);
    this.#saveTimer = setTimeout(() => void this.flush(), Math.max(0, due - now));
  }

  /** Writes what the editor plans for `key` until it plans nothing more. */
  #save(key: string): Promise<void> {
    const kept = this.#kept.get(key);
    if (!kept) return Promise.resolve();
    kept.saving = kept.saving.then(async () => {
      const editor = this.#editor;
      while (editor && this.#kept.get(key) === kept) {
        try {
          const plan = editor.projectPlan(key);
          if (!plan) return;
          for (const [hash, bytes] of plan.blobs) await kept.store.putBlob(hash, bytes);
          const changes = plan.changes.map(
            ([collection, record, value]): Change =>
              value ? { put: { collection, key: record, value } } : { delete: { collection, key: record } },
          );
          const revision = await kept.store.commit(plan.expected, changes);
          if (this.#editor !== editor) return;
          editor.projectSaved(key, revision);
          this.#dispatch(editor);
        } catch (cause) {
          if (this.#editor !== editor) return;
          editor.projectFailed(key, cause instanceof Error ? cause.message : String(cause));
          this.#dispatch(editor);
          // Tried again with the next edit, or after the longest wait.
          this.#unsavedSince = undefined;
          clearTimeout(this.#saveTimer);
          this.#saveTimer = setTimeout(() => void this.flush(), this.#saveAfter.longestMs);
          return;
        }
      }
    });
    return kept.saving;
  }

  /** The name is reserved before the editor associates the session with its Project. */
  async #place(session: number, key: string, store: HeldProjectStore, attachments: readonly Attachment[]): Promise<OkReply> {
    let reply: OkReply;
    try {
      const editor = this.#live();
      const request: Request = { id: this.#nextId++, cmd: "session_save", session, path: key };
      const answer = editor.handleWith(JSON.stringify(request), [...attachments]);
      reply = readReply(answer.reply, request.cmd);
    } catch (cause) {
      store.close();
      await this.#library.delete(key).catch(() => undefined);
      throw asProtocolError(cause, "bad_reply");
    }
    this.#unkept.delete(session);
    this.#kept.set(key, { store, saving: Promise.resolve() });
    this.#dispatch(this.#live());
    await this.#finishSave(key);
    return reply;
  }

  async #finishSave(key: string): Promise<void> {
    await this.#save(key);
    const problem = this.#sessions(this.#live()).find((info) => info.file === key && info.save_problem)?.save_problem;
    if (problem) throw new ProtocolError({ code: "io", message: problem });
  }

  /** Lets go of the stores no session is kept in any more. */
  #release(editor: WasmEditor): void {
    if (this.#kept.size === 0) return;
    const open = new Set(editor.projectKeys());
    for (const [key, kept] of this.#kept) {
      if (open.has(key)) continue;
      this.#kept.delete(key);
      void kept.saving.finally(() => kept.store.close());
    }
  }

  async #openProject(key: string, unlocked: boolean): Promise<OkReply> {
    const editor = this.#live();
    let store = this.#kept.get(key)?.store;
    let elsewhere: string | undefined;
    const held = store !== undefined;
    if (!store) {
      try {
        store = await this.#library.open(key, unlocked ? "steal" : "write");
      } catch (cause) {
        if (!(cause instanceof LockedError)) throw asProtocolError(cause, "io");
        store = await this.#library.open(key, "read");
        elsewhere = "another tab";
      }
    }
    let session: number;
    let empty = false;
    try {
      const snapshot = await store.read(JSON.parse(editor.projectQueries()) as Query[]);
      empty = snapshot.revision === 0;
      const records = snapshot.records.map(
        (record): StoredRecord => [record.collection, record.key, record.value],
      );
      const blobs: Array<[string, Uint8Array]> = [];
      for (const hash of editor.projectBlobs(snapshot.revision, records)) {
        blobs.push([hash, await store.getBlob(hash)]);
      }
      session = editor.openProject(key, snapshot.revision, records, blobs, elsewhere);
    } catch (cause) {
      if (!held) {
        store.close();
        // Opening made the store; one that holds nothing is not left behind.
        if (empty && elsewhere === undefined) await this.#library.delete(key);
      }
      throw asProtocolError(cause, "io");
    }
    if (!held) {
      if (elsewhere === undefined && editor.projectKeys().includes(key)) {
        this.#kept.set(key, { store, saving: Promise.resolve() });
      } else {
        // All of it is in the editor now, and a reader writes nothing.
        store.close();
      }
    }
    this.#dispatch(editor);
    const info = this.#sessions(editor).find((s) => s.session === session);
    return { body: { result: "session", session, warnings: info?.warnings ?? [] }, rev: info?.rev ?? 0 };
  }

  readFile(key: string): Promise<Uint8Array | undefined> {
    this.#live();
    return this.#storage.read(key);
  }

  /** `rev` is unused: the editor already holds that revision or newer. */
  feed(replica: WasmReplica, session: number, rev: number): Promise<number> {
    return this.#feeds.run(session, rev, () => {
      try {
        return Promise.resolve(replica.syncFromEditor(this.#live(), session));
      } catch (cause) {
        return Promise.reject(asProtocolError(cause));
      }
    });
  }

  onEvent(listener: (event: Event) => void): Unsubscribe {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  }

  /** Idempotent; every later call rejects as closed. */
  close(): void {
    clearTimeout(this.#saveTimer);
    for (const kept of this.#kept.values()) kept.store.close();
    this.#kept.clear();
    this.#editor?.free();
    this.#editor = undefined;
    this.#prepared = undefined;
    this.#listeners.clear();
  }

  async #draw(
    art: keyof ArtRequests,
    artwork: readonly Attachment[],
  ): Promise<OkReplyWithPayload> {
    await painted();
    if (!this.#prepared || !sameBytes(this.#prepared.artwork, artwork)) {
      try {
        const requests = this.#live().expressionArtRequests([...artwork]);
        this.#prepared = { artwork, requests };
      } catch (cause) {
        throw asProtocolError(cause, "bad_request");
      }
    }
    const request = this.#prepared.requests[art];
    if (typeof request === "string") {
      throw new ProtocolError({ code: "bad_request", message: request });
    }
    return this.#openai.draw(art, request);
  }

  #live(): WasmEditor {
    const editor = this.#editor;
    if (!editor) throw new ProtocolError({ code: "closed", message: "the editor is closed" });
    return editor;
  }

  #dispatch(editor: WasmEditor): void {
    for (const text of editor.drainEvents()) {
      let event: Event;
      try {
        event = JSON.parse(text) as Event;
      } catch {
        // An unreadable event is a memory bug; don't blame this command.
        continue;
      }
      // Copy: a listener may unsubscribe while being told.
      for (const listener of [...this.#listeners]) listener(event);
    }
  }

  /**
   * Drains rather than copies, so the map never holds a second copy of every
   * texture. A `saved` reply names its key, since it may overwrite one.
   */
  async #drainBytes(editor: WasmEditor, before: Set<string>, reply: OkReply): Promise<void> {
    const keys = editor.writtenKeys().filter((key) => !before.has(key));
    const saved = reply.body.result === "saved" ? reply.body.path : undefined;
    if (saved !== undefined && !keys.includes(saved)) keys.push(saved);

    for (const key of keys) {
      const bytes = editor.takeBytes(key);
      if (!bytes) {
        if (key !== saved) continue;
        // A write reporting no bytes would make the caller believe it is on disk.
        throw new ProtocolError({
          code: "bad_reply",
          message: `save reported ${key} but staged no bytes for it`,
        });
      }
      await this.#storage.write(key, bytes);
    }
  }
}

function rigs(command: Command): boolean {
  return (
    command.cmd === "session_create" &&
    (command.source?.format === "see_through" || command.source?.format === "layer_stack")
  );
}

/** Rigging blocks this thread, so the page first shows that it has started. */
function painted(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 50));
}

/** Drawing again from the same artwork saves the slow pass that prepares the picture. */
function sameBytes(a: readonly Attachment[], b: readonly Attachment[]): boolean {
  return (
    a.length === b.length &&
    a.every(([name, bytes], i) => name === b[i]![0] && bytes === b[i]![1])
  );
}

function writesBytes(command: Command): boolean {
  return command.cmd === "clm_export" || command.cmd === "manifest_export";
}
