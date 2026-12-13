/**
 * Where a Project's bytes are kept, as `catchlight-project`'s `ProjectStore`
 * is in Rust: small records under a string key in a named collection, and
 * blobs named by the SHA-256 of their bytes. A store gives neither any
 * meaning. Every call is one round trip for a store that is far away, and
 * can be repeated safely except `commit`, which answers with a conflict.
 */
export interface ProjectStore {
  /**
   * What `queries` select, in their order, all as of one revision. A record
   * two queries select is returned twice.
   */
  read(queries: readonly Query[]): Promise<Snapshot>;
  /** The collections that hold a record, sorted as keys are. */
  collections(): Promise<string[]>;
  /**
   * Applies `changes` in order, all of them or none, and moves the revision
   * on by one. Rejects with [`ConflictError`] unless the store is at
   * `expected`. Deleting a missing record is not an error.
   */
  commit(expected: number, changes: readonly Change[]): Promise<number>;
  /** Each blob's length in bytes, or `null` for one the store lacks. */
  statBlobs(hashes: readonly string[]): Promise<(number | null)[]>;
  /**
   * Keeps `bytes`, which must hash to `hash`. A blob the store already has
   * is left as it is. Blobs stand outside the revision: put one before
   * committing the record that names it.
   */
  putBlob(hash: string, bytes: Uint8Array): Promise<void>;
  /** The blob's bytes, or those of `range` cut as [`clampRange`] cuts it. */
  getBlob(hash: string, range?: ByteRange): Promise<Uint8Array>;
  /** Every blob, sorted by hash. */
  listBlobs(): Promise<BlobStat[]>;
  /**
   * Deleting a missing blob is not an error. A store never deletes a blob
   * on its own: which ones no record names is the caller's to know.
   */
  deleteBlobs(hashes: readonly string[]): Promise<void>;
}

/**
 * A collection's records: those under `keys` when given, else those whose
 * key starts with `prefix`, else all. They come back sorted by key as
 * [`compareKeys`] sorts, each once; a key with no record selects nothing.
 */
export interface Query {
  collection: string;
  keys?: readonly string[];
  prefix?: string;
}

export interface ProjectRecord {
  collection: string;
  key: string;
  value: Uint8Array;
}

export interface Snapshot {
  /** Counts the store's commits from zero, the empty store. */
  revision: number;
  records: ProjectRecord[];
}

export type Change = { put: ProjectRecord } | { delete: { collection: string; key: string } };

/** Bytes `start` up to, not including, `end`. */
export interface ByteRange {
  start: number;
  end: number;
}

export interface BlobStat {
  /** 64 lowercase hex digits. */
  hash: string;
  len: number;
}

export class ConflictError extends Error {
  readonly expected: number;
  readonly actual: number;
  constructor(expected: number, actual: number) {
    super(`the project is at revision ${actual}, not ${expected}`);
    this.name = "ConflictError";
    this.expected = expected;
    this.actual = actual;
  }
}

export class MissingBlobError extends Error {
  readonly hash: string;
  constructor(hash: string) {
    super(`the project has no blob ${hash}`);
    this.name = "MissingBlobError";
    this.hash = hash;
  }
}

export class HashMismatchError extends Error {
  readonly hash: string;
  constructor(hash: string) {
    super(`these bytes do not hash to ${hash}`);
    this.name = "HashMismatchError";
    this.hash = hash;
  }
}

/**
 * Copies all that `from` holds into `to`, which must be at revision zero:
 * every blob, then every record in one commit. Blobs `to` holds already
 * are not sent again. Retry once if the source revision changes.
 */
export async function copyProject(from: ProjectStore, to: ProjectStore): Promise<number> {
  let expected = (await from.read([])).revision;
  const staged: string[] = [];
  for (let attempt = 0; ; attempt++) {
    const queries = (await from.collections()).map((collection) => ({ collection }));
    const snapshot = await from.read(queries);
    let actual = snapshot.revision;
    if (actual === expected) {
      const hashes = (await from.listBlobs()).map((blob) => blob.hash);
      if (staged.length > 0) {
        const remaining = new Set(hashes);
        for (const hash of staged) if (!remaining.has(hash)) throw new MissingBlobError(hash);
      }
      const held = await to.statBlobs(hashes);
      for (const [at, hash] of hashes.entries()) {
        if (held[at] !== null) continue;
        await to.putBlob(hash, await from.getBlob(hash));
        staged.push(hash);
      }
      actual = (await from.read([])).revision;
      if (actual === expected) return to.commit(0, snapshot.records.map((put) => ({ put })));
    }
    if (attempt > 0) throw new ConflictError(expected, actual);
    expected = actual;
  }
}

export class ProjectExistsError extends Error {
  constructor() {
    super("That project already exists. Choose a new name.");
    this.name = "ProjectExistsError";
  }
}

/** A store opened to read refuses every change with this. */
export class ReadOnlyError extends Error {
  constructor() {
    super("the project is open for reading only");
    this.name = "ReadOnlyError";
  }
}

/** One handle writes a Project at a time; opening it to write while another does is refused with this. */
export class LockedError extends Error {
  constructor() {
    super("the project is open for writing elsewhere");
    this.name = "LockedError";
  }
}

/** The name a blob of these bytes goes by. */
export function blobHash(bytes: Uint8Array): Promise<string> {
  return digest(exact(bytes));
}

/** Hash and store the same snapshot, even if the caller reuses its buffer during the digest. */
export async function checkedBlob(hash: string, bytes: Uint8Array): Promise<Uint8Array<ArrayBuffer>> {
  const copy = exact(bytes);
  if ((await digest(copy)) !== hash) throw new HashMismatchError(hash);
  return copy;
}

async function digest(bytes: Uint8Array<ArrayBuffer>): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/**
 * `range` cut to a blob of `len` bytes: an end past the blob stops at its
 * end, and a start past it leaves nothing. A reversed range is empty.
 */
export function clampRange(range: ByteRange | undefined, len: number): ByteRange {
  if (!range) return { start: 0, end: len };
  const start = Math.min(range.start, len);
  return { start, end: Math.max(start, Math.min(range.end, len)) };
}

/**
 * Orders keys by their UTF-8 bytes, as every store does. A plain string
 * comparison goes by UTF-16 units, which puts U+E000 to U+FFFF after the
 * surrogates of everything above them.
 */
export function compareKeys(a: string, b: string): number {
  const shared = Math.min(a.length, b.length);
  for (let at = 0; at < shared; at++) {
    const x = a.charCodeAt(at);
    const y = b.charCodeAt(at);
    if (x !== y) return byCodePoint(x) - byCodePoint(y);
  }
  return a.length - b.length;
}

function byCodePoint(unit: number): number {
  if (unit < 0xd800) return unit;
  return unit < 0xe000 ? unit + 0x2000 : unit - 0x800;
}

/** A copy over a buffer of its own: a view may sit in a far larger one. */
function exact(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  return new Uint8Array(bytes);
}

function selected<T>(query: Query, keys: Iterable<string>, of: (key: string) => T | undefined): T[] {
  let wanted: string[];
  if (query.keys) {
    wanted = [...new Set(query.keys)];
  } else {
    const prefix = query.prefix ?? "";
    wanted = [...keys].filter((key) => key.startsWith(prefix));
  }
  const found: T[] = [];
  for (const key of wanted.sort(compareKeys)) {
    const value = of(key);
    if (value !== undefined) found.push(value);
  }
  return found;
}

/**
 * A Project that lasts as long as this object: for tests, and for a Project
 * not yet given a place to be kept.
 */
export class MemoryProjectStore implements ProjectStore {
  #revision = 0;
  #records = new Map<string, Map<string, Uint8Array>>();
  #blobs = new Map<string, Uint8Array>();

  read(queries: readonly Query[]): Promise<Snapshot> {
    const records = queries.flatMap((query) => {
      const collection = this.#records.get(query.collection);
      if (!collection) return [];
      return selected(query, collection.keys(), (key): ProjectRecord | undefined => {
        const value = collection.get(key);
        return value && { collection: query.collection, key, value: exact(value) };
      });
    });
    return Promise.resolve({ revision: this.#revision, records });
  }

  collections(): Promise<string[]> {
    const held = [...this.#records].filter(([, records]) => records.size > 0);
    return Promise.resolve(held.map(([collection]) => collection).sort(compareKeys));
  }

  commit(expected: number, changes: readonly Change[]): Promise<number> {
    if (expected !== this.#revision) {
      return Promise.reject(new ConflictError(expected, this.#revision));
    }
    for (const change of changes) {
      if ("put" in change) {
        const { collection, key, value } = change.put;
        let records = this.#records.get(collection);
        if (!records) this.#records.set(collection, (records = new Map()));
        records.set(key, exact(value));
      } else {
        this.#records.get(change.delete.collection)?.delete(change.delete.key);
      }
    }
    return Promise.resolve(++this.#revision);
  }

  statBlobs(hashes: readonly string[]): Promise<(number | null)[]> {
    return Promise.resolve(hashes.map((hash) => this.#blobs.get(hash)?.length ?? null));
  }

  async putBlob(hash: string, bytes: Uint8Array): Promise<void> {
    const copy = await checkedBlob(hash, bytes);
    if (!this.#blobs.has(hash)) this.#blobs.set(hash, copy);
  }

  getBlob(hash: string, range?: ByteRange): Promise<Uint8Array> {
    const bytes = this.#blobs.get(hash);
    if (!bytes) return Promise.reject(new MissingBlobError(hash));
    const { start, end } = clampRange(range, bytes.length);
    return Promise.resolve(bytes.slice(start, end));
  }

  listBlobs(): Promise<BlobStat[]> {
    const hashes = [...this.#blobs.keys()].sort();
    return Promise.resolve(hashes.map((hash) => ({ hash, len: this.#blobs.get(hash)?.length ?? 0 })));
  }

  deleteBlobs(hashes: readonly string[]): Promise<void> {
    for (const hash of hashes) this.#blobs.delete(hash);
    return Promise.resolve();
  }
}

const META = "meta";
const RECORDS = "records";
const BLOBS = "blobs";
const CHUNKS = "chunks";
const REVISION = "revision";

/**
 * A blob is kept in pieces of this many bytes, so a range is read without
 * the rest of it and no browser is asked to keep a `Blob` in a database.
 */
const CHUNK = 1 << 20;

function settled<T>(request: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("the database request failed"));
  });
}

function finished(transaction: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(transaction.error ?? new Error("the transaction was aborted"));
  });
}

/** The first string after every string that starts with `prefix`, if any. */
function pastPrefix(prefix: string): string | undefined {
  let end = prefix.length;
  while (end > 0 && prefix.charCodeAt(end - 1) === 0xffff) end--;
  if (end === 0) return undefined;
  return prefix.slice(0, end - 1) + String.fromCharCode(prefix.charCodeAt(end - 1) + 1);
}

/** The part of the Web Locks API a store holds its writer's lock with. */
export interface LockRequests {
  request(
    name: string,
    options: { ifAvailable?: boolean; steal?: boolean },
    held: (lock: unknown) => Promise<void>,
  ): Promise<void>;
}

export interface IndexedDbOpenOptions {
  factory?: IDBFactory;
  /**
   * `write`, the default, is refused with [`LockedError`] while another
   * tab or worker writes the Project. `read` opens it alongside a writer
   * and refuses every change. `steal` takes the writing over: the handle
   * that had it reads from then on. No tab is ever locked out for good,
   * since the browser lets go of a lock with the page that held it.
   * `create` writes only if this call created the database.
   */
  mode?: "write" | "read" | "steal" | "create";
  /** `navigator.locks` by default. `null`, or a browser without it, writes unlocked. */
  locks?: LockRequests | null | undefined;
}

/** A Project in an IndexedDB database of its own. */
export class IndexedDbProjectStore implements ProjectStore {
  readonly name: string;
  #db: IDBDatabase;
  #readOnly: boolean;
  #release: (() => void) | undefined;

  private constructor(name: string, db: IDBDatabase, readOnly: boolean) {
    this.name = name;
    this.#db = db;
    this.#readOnly = readOnly;
  }

  /** Opens the Project kept under `name`, making an empty one if there is none. */
  static async open(name: string, options: IndexedDbOpenOptions = {}): Promise<IndexedDbProjectStore> {
    const mode = options.mode ?? "write";
    const factory = options.factory ?? indexedDB;
    const db = await IndexedDbProjectStore.#database(name, factory, mode === "create");
    const store = new IndexedDbProjectStore(name, db, mode === "read");
    const locks = options.locks === undefined ? globalThis.navigator?.locks : options.locks;
    if (mode !== "read" && locks) {
      try {
        await store.#lock(locks, mode === "steal");
      } catch (error) {
        store.#db.close();
        throw error;
      }
    }
    return store;
  }

  /** Removes the database under `name`, once every handle on it is closed. */
  static destroy(name: string, factory: IDBFactory = indexedDB): Promise<void> {
    return new Promise((resolve, reject) => {
      const request = factory.deleteDatabase(name);
      request.onsuccess = () => resolve();
      request.onerror = () => reject(request.error ?? new Error(`could not delete ${name}`));
    });
  }

  /** Resolves once the lock is held, and holds it until `close` or until it is stolen. */
  #lock(locks: LockRequests, steal: boolean): Promise<void> {
    return new Promise((resolve, reject) => {
      const request = locks.request(`catchlight-project:${this.name}`, steal ? { steal } : { ifAvailable: true }, (lock) => {
        if (lock === null) {
          reject(new LockedError());
          return Promise.resolve();
        }
        resolve();
        return new Promise<void>((release) => (this.#release = release));
      });
      // Rejected when the lock is stolen, or cannot be asked for at all.
      request.catch((error: unknown) => {
        this.#readOnly = true;
        this.#release = undefined;
        reject(error instanceof Error ? error : new Error(String(error)));
      });
    });
  }

  /** Whether this handle only reads: opened so, or its lock was taken over. */
  get readOnly(): boolean {
    return this.#readOnly;
  }

  static async #database(name: string, factory: IDBFactory, create: boolean): Promise<IDBDatabase> {
    const opening = factory.open(name, 1);
    // Only the first opener sees oldVersion zero, even without Web Locks.
    let created = false;
    opening.onupgradeneeded = (event) => {
      created = event.oldVersion === 0;
      const db = opening.result;
      db.createObjectStore(META);
      // Keyed `[collection, key]`.
      db.createObjectStore(RECORDS);
      // Keyed by hash; holds the blob's length.
      db.createObjectStore(BLOBS);
      // Keyed `[hash, index]`.
      db.createObjectStore(CHUNKS);
    };
    const db = await settled(opening);
    if (create && !created) {
      db.close();
      throw new ProjectExistsError();
    }
    return db;
  }

  close(): void {
    this.#release?.();
    this.#release = undefined;
    this.#db.close();
  }

  async read(queries: readonly Query[]): Promise<Snapshot> {
    const transaction = this.#db.transaction([META, RECORDS], "readonly");
    const stored = transaction.objectStore(RECORDS);
    const revision = settled<number | undefined>(transaction.objectStore(META).get(REVISION));
    const answers = queries.map(async (query): Promise<ProjectRecord[]> => {
      const { collection } = query;
      const record = (key: string, value: ArrayBuffer): ProjectRecord => {
        return { collection, key, value: new Uint8Array(value) };
      };
      if (query.keys) {
        const keys = [...new Set(query.keys)].sort(compareKeys);
        const values = await Promise.all(
          keys.map((key) => settled<ArrayBuffer | undefined>(stored.get([collection, key]))),
        );
        return keys.flatMap((key, at) => {
          const value = values[at];
          return value ? [record(key, value)] : [];
        });
      }
      const prefix = query.prefix ?? "";
      const past = pastPrefix(prefix);
      // An array sorts after every string, so `[collection, []]` is past
      // the collection's last key.
      const run = IDBKeyRange.bound([collection, prefix], [collection, past ?? []], false, true);
      const [keys, values] = await Promise.all([
        settled(stored.getAllKeys(run)),
        settled<ArrayBuffer[]>(stored.getAll(run)),
      ]);
      const records = keys.flatMap((key, at) => {
        const value = values[at];
        return Array.isArray(key) && typeof key[1] === "string" && value ? [record(key[1], value)] : [];
      });
      return records.sort((a, b) => compareKeys(a.key, b.key));
    });
    const records = (await Promise.all(answers)).flat();
    return { revision: (await revision) ?? 0, records };
  }

  async collections(): Promise<string[]> {
    const stored = this.#db.transaction(RECORDS, "readonly").objectStore(RECORDS);
    const collections: string[] = [];
    await new Promise<void>((resolve, reject) => {
      const walking = stored.openKeyCursor();
      walking.onerror = () => reject(walking.error ?? new Error("the database request failed"));
      walking.onsuccess = () => {
        const cursor = walking.result;
        const key = cursor?.key;
        if (!cursor || !Array.isArray(key) || typeof key[0] !== "string") return resolve();
        collections.push(key[0]);
        // An array sorts after every string: on to the next collection.
        cursor.continue([key[0], []]);
      };
    });
    return collections.sort(compareKeys);
  }

  async commit(expected: number, changes: readonly Change[]): Promise<number> {
    if (this.#readOnly) throw new ReadOnlyError();
    const transaction = this.#db.transaction([META, RECORDS], "readwrite");
    const done = finished(transaction);
    const meta = transaction.objectStore(META);
    const stored = transaction.objectStore(RECORDS);
    const actual = (await settled<number | undefined>(meta.get(REVISION))) ?? 0;
    if (actual !== expected) {
      done.catch(() => undefined);
      transaction.abort();
      throw new ConflictError(expected, actual);
    }
    for (const change of changes) {
      if ("put" in change) {
        const { collection, key, value } = change.put;
        stored.put(exact(value).buffer, [collection, key]);
      } else {
        stored.delete([change.delete.collection, change.delete.key]);
      }
    }
    meta.put(expected + 1, REVISION);
    await done;
    return expected + 1;
  }

  async statBlobs(hashes: readonly string[]): Promise<(number | null)[]> {
    if (hashes.length === 0) return [];
    const blobs = this.#db.transaction(BLOBS, "readonly").objectStore(BLOBS);
    const lens = await Promise.all(hashes.map((hash) => settled<number | undefined>(blobs.get(hash))));
    return lens.map((len) => len ?? null);
  }

  async putBlob(hash: string, bytes: Uint8Array): Promise<void> {
    if (this.#readOnly) throw new ReadOnlyError();
    // Hashed before the transaction opens: one left idle across an await
    // on anything but its own requests commits itself.
    const copy = await checkedBlob(hash, bytes);
    if (this.#readOnly) throw new ReadOnlyError();
    const transaction = this.#db.transaction([BLOBS, CHUNKS], "readwrite");
    const done = finished(transaction);
    const blobs = transaction.objectStore(BLOBS);
    if ((await settled(blobs.count(hash))) === 0) {
      const chunks = transaction.objectStore(CHUNKS);
      for (let at = 0, index = 0; at < copy.length; at += CHUNK, index++) {
        chunks.put(copy.slice(at, at + CHUNK).buffer, [hash, index]);
      }
      blobs.put(copy.length, hash);
    }
    await done;
  }

  async getBlob(hash: string, range?: ByteRange): Promise<Uint8Array> {
    const transaction = this.#db.transaction([BLOBS, CHUNKS], "readonly");
    const len = await settled<number | undefined>(transaction.objectStore(BLOBS).get(hash));
    if (len === undefined) throw new MissingBlobError(hash);
    const { start, end } = clampRange(range, len);
    const bytes = new Uint8Array(end - start);
    if (end === start) return bytes;
    const first = Math.floor(start / CHUNK);
    const last = Math.floor((end - 1) / CHUNK);
    const chunks = await settled<ArrayBuffer[]>(
      transaction.objectStore(CHUNKS).getAll(IDBKeyRange.bound([hash, first], [hash, last])),
    );
    if (chunks.length !== last - first + 1) throw new MissingBlobError(hash);
    chunks.forEach((chunk, nth) => {
      const from = (first + nth) * CHUNK;
      const piece = new Uint8Array(chunk).subarray(
        Math.max(start - from, 0),
        Math.min(end - from, chunk.byteLength),
      );
      bytes.set(piece, Math.max(from - start, 0));
    });
    return bytes;
  }

  async listBlobs(): Promise<BlobStat[]> {
    const blobs = this.#db.transaction(BLOBS, "readonly").objectStore(BLOBS);
    const [hashes, lens] = await Promise.all([
      settled(blobs.getAllKeys()),
      settled<number[]>(blobs.getAll()),
    ]);
    return hashes.map((hash, at) => ({ hash: String(hash), len: lens[at] ?? 0 }));
  }

  async deleteBlobs(hashes: readonly string[]): Promise<void> {
    if (this.#readOnly) throw new ReadOnlyError();
    if (hashes.length === 0) return;
    const transaction = this.#db.transaction([BLOBS, CHUNKS], "readwrite");
    const done = finished(transaction);
    for (const hash of hashes) {
      transaction.objectStore(BLOBS).delete(hash);
      transaction.objectStore(CHUNKS).delete(IDBKeyRange.bound([hash, 0], [hash, Infinity]));
    }
    await done;
  }
}
