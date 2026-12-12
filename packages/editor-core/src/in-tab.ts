/**
 * The editor inside this tab, behind the same [`Backend`] seam so it can move
 * into a Worker untouched. Events are dispatched before `send` resolves, so a
 * `Session`'s bounded wait never fires here.
 */

import type { Command, Event } from "./protocol.gen.js";
import type {
  Attachment,
  Backend,
  OkReply,
  OkReplyWithPayload,
  Request,
  Unsubscribe,
} from "./backend.js";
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
import { LockedError } from "./project-store.js";
import type { Change, Query } from "./project-store.js";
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

  /** Takes ownership of `editor`: [`close`] frees it. */
  constructor(editor: WasmEditor, storage: Storage, options: InTabOptions = {}) {
    this.#editor = editor;
    this.#storage = storage;
    this.#library =
      options.projects ??
      (typeof indexedDB === "undefined" ? new MemoryProjectLibrary() : new IndexedDbProjectLibrary());
    this.#saveAfter = options.saveAfter ?? { quietMs: 200, longestMs: 1000 };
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
    if (command.cmd === "session_open" && isProjectKey(command.path)) {
      return this.#openProject(command.path, command.unlocked ?? false);
    }
    // The editor only says whether its Projects are saved: saving them is this tab's.
    if (command.cmd === "session_close" || (command.cmd === "session_save" && !command.path)) {
      await this.flush();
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
    if (written) await this.#drainBytes(editor, written, reply);
    if (command.cmd === "session_save" && command.path && reply.body.result === "saved") {
      await this.#place(editor, reply.body.path);
    }
    this.#release(editor);
    if (this.#kept.size > 0) this.#saveSoon();
    return answer.payload === undefined ? reply : { ...reply, payload: answer.payload };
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
          editor.projectSaved(key, await kept.store.commit(plan.expected, changes));
          this.#dispatch(editor);
        } catch (cause) {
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

  /** A session was just given `key`: the store there starts empty and is saved at once. */
  async #place(editor: WasmEditor, key: string): Promise<void> {
    if (!this.#kept.has(key)) {
      let store: HeldProjectStore;
      try {
        store = await this.#library.create(key);
      } catch (cause) {
        editor.projectFailed(key, cause instanceof Error ? cause.message : String(cause));
        this.#dispatch(editor);
        throw new ProtocolError({ code: "io", message: `could not keep ${key}: ${String(cause)}` });
      }
      this.#kept.set(key, { store, saving: Promise.resolve() });
    }
    await this.#save(key);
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
    try {
      const snapshot = await store.read(JSON.parse(editor.projectQueries()) as Query[]);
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
        const empty = (await store.read([])).revision === 0;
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
    const listed = readReply(editor.handle(JSON.stringify({ id: this.#nextId++, cmd: "session_list" })), "session_list");
    const info =
      listed.body.result === "sessions" ? listed.body.sessions.find((s) => s.session === session) : undefined;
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
  return command.cmd === "session_create" && command.source?.format === "see_through";
}

/** Rigging blocks this thread, so the page first shows that it has started. */
function painted(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 50));
}

/** Both pictures come from one slow pass over the same artwork. */
function sameBytes(a: readonly Attachment[], b: readonly Attachment[]): boolean {
  return (
    a.length === b.length &&
    a.every(([name, bytes], i) => name === b[i]![0] && bytes === b[i]![1])
  );
}

function writesBytes(command: Command): boolean {
  return command.cmd === "clm_export" || command.cmd === "manifest_export";
}
