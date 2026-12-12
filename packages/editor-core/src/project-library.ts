/**
 * Where the Projects of an editor in this tab are kept: one
 * [`ProjectStore`] for each key a session is saved under.
 */

import { IndexedDbProjectStore, LockedError, MemoryProjectStore } from "./project-store.js";
import type { LockRequests, ProjectStore } from "./project-store.js";

/** A store the library opened, to be closed when no session is kept in it. */
export type HeldProjectStore = ProjectStore & { close(): void };

export interface ProjectLibrary {
  /**
   * The store under `key`. To `write` it rejects with [`LockedError`] while
   * another tab does; `steal` takes the writing from that tab; `read` opens
   * alongside it. A key nothing was saved under opens an empty store.
   */
  open(key: string, mode: "write" | "read" | "steal"): Promise<HeldProjectStore>;
  /** A new, empty store under `key`, held to write, in place of any there. */
  create(key: string): Promise<HeldProjectStore>;
  /** Every key a Project is kept under, sorted. */
  list(): Promise<string[]>;
  /** Removing a missing key is not an error. */
  delete(key: string): Promise<void>;
}

const DATABASE = "catchlight-project:";

/** Each Project in an IndexedDB database of its own, written by one tab at a time. */
export class IndexedDbProjectLibrary implements ProjectLibrary {
  #factory: IDBFactory;
  #locks: LockRequests | null | undefined;

  constructor(factory: IDBFactory = indexedDB, locks?: LockRequests | null) {
    this.#factory = factory;
    this.#locks = locks;
  }

  open(key: string, mode: "write" | "read" | "steal"): Promise<HeldProjectStore> {
    return IndexedDbProjectStore.open(DATABASE + key, { factory: this.#factory, locks: this.#locks, mode });
  }

  async create(key: string): Promise<HeldProjectStore> {
    // Held before it is emptied, so that no other tab's Project is.
    const held = await this.open(key, "write");
    if ((await held.read([])).revision === 0) return held;
    held.close();
    await this.delete(key);
    return this.open(key, "write");
  }

  async list(): Promise<string[]> {
    const databases = await this.#factory.databases();
    return databases
      .map((database) => database.name ?? "")
      .filter((name) => name.startsWith(DATABASE))
      .map((name) => name.slice(DATABASE.length))
      .sort();
  }

  delete(key: string): Promise<void> {
    return IndexedDbProjectStore.destroy(DATABASE + key, this.#factory);
  }
}

/** Projects that last as long as the page: for tests, and hosts without IndexedDB. */
export class MemoryProjectLibrary implements ProjectLibrary {
  readonly stores = new Map<string, MemoryProjectStore>();
  #writing = new Set<string>();

  open(key: string, mode: "write" | "read" | "steal"): Promise<HeldProjectStore> {
    if (mode === "write" && this.#writing.has(key)) return Promise.reject(new LockedError());
    let store = this.stores.get(key);
    if (!store) this.stores.set(key, (store = new MemoryProjectStore()));
    if (mode === "read") return Promise.resolve(held(store, () => {}));
    this.#writing.add(key);
    return Promise.resolve(held(store, () => this.#writing.delete(key)));
  }

  async create(key: string): Promise<HeldProjectStore> {
    if (this.#writing.has(key)) throw new LockedError();
    this.stores.delete(key);
    return this.open(key, "write");
  }

  list(): Promise<string[]> {
    return Promise.resolve([...this.stores.keys()].sort());
  }

  delete(key: string): Promise<void> {
    this.stores.delete(key);
    return Promise.resolve();
  }
}

function held(store: ProjectStore, close: () => void): HeldProjectStore {
  return {
    read: (queries) => store.read(queries),
    collections: () => store.collections(),
    commit: (expected, changes) => store.commit(expected, changes),
    statBlobs: (hashes) => store.statBlobs(hashes),
    putBlob: (hash, bytes) => store.putBlob(hash, bytes),
    getBlob: (hash, range) => store.getBlob(hash, range),
    listBlobs: () => store.listBlobs(),
    deleteBlobs: (hashes) => store.deleteBlobs(hashes),
    close,
  };
}

/** Whether a key names a `.clp` Project rather than a `.clm` model. */
export function isProjectKey(key: string): boolean {
  return key.toLowerCase().endsWith(".clp");
}
