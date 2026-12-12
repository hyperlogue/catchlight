/**
 * A `.clp` file held in memory, as a [`ProjectStore`]: read one someone
 * brought with [`ClpProjectStore.fromBytes`], or fill an empty one and take
 * its [`toBytes`] away. Copy to or from the tab's own store with
 * [`copyProject`]. The wasm module behind it holds SQLite, so load it only
 * for this.
 */

import type { BlobStat, ByteRange, Change, ProjectRecord, ProjectStore, Query, Snapshot } from "./project-store.js";
import {
  blobHash,
  clampRange,
  ConflictError,
  HashMismatchError,
  MissingBlobError,
} from "./project-store.js";

/** `@catchlight/wasm/clp.js`'s `Clp`, declared structurally so the host injects the module. */
export interface WasmClp {
  free(): void;
  toBytes(): Uint8Array;
  revision(): number;
  collections(): string[];
  /** The keys of `collection` that start with `prefix`, sorted. */
  keys(collection: string, prefix: string): string[];
  get(collection: string, key: string): Uint8Array | undefined;
  /** One change per index: a `Uint8Array` is put, `null` deletes. */
  commit(expected: number, collections: string[], keys: string[], values: (Uint8Array | null)[]): number;
  blobLen(hash: string): number | undefined;
  putBlob(hash: string, bytes: Uint8Array): void;
  getBlob(hash: string, start: number, end: number): Uint8Array;
  listBlobs(): string[];
  deleteBlob(hash: string): void;
}

export interface ClpModule {
  Clp: { new (): WasmClp; fromBytes(bytes: Uint8Array): WasmClp };
}

export class ClpProjectStore implements ProjectStore {
  #clp: WasmClp;

  private constructor(clp: WasmClp) {
    this.#clp = clp;
  }

  /** A new, empty Project. */
  static empty(module: ClpModule): ClpProjectStore {
    return new ClpProjectStore(new module.Clp());
  }

  /** The Project in a `.clp` file's bytes; throws when they are not one. */
  static fromBytes(module: ClpModule, bytes: Uint8Array): ClpProjectStore {
    return new ClpProjectStore(module.Clp.fromBytes(bytes));
  }

  /** The `.clp` file this Project is. */
  toBytes(): Uint8Array {
    return this.#clp.toBytes();
  }

  /** Frees the memory the Project is held in; the store is unusable after. */
  close(): void {
    this.#clp.free();
  }

  read(queries: readonly Query[]): Promise<Snapshot> {
    return this.#now(() => {
      const records = queries.flatMap(({ collection, keys, prefix }): ProjectRecord[] => {
        const held = this.#clp.keys(collection, keys ? "" : (prefix ?? ""));
        const wanted = keys ? new Set(keys) : undefined;
        return held.flatMap((key) => {
          if (wanted && !wanted.has(key)) return [];
          const value = this.#clp.get(collection, key);
          return value ? [{ collection, key, value }] : [];
        });
      });
      return { revision: this.#clp.revision(), records };
    });
  }

  collections(): Promise<string[]> {
    return this.#now(() => this.#clp.collections());
  }

  commit(expected: number, changes: readonly Change[]): Promise<number> {
    return this.#now(() => {
      const actual = this.#clp.revision();
      if (actual !== expected) throw new ConflictError(expected, actual);
      const at = changes.map((change) => ("put" in change ? change.put : change.delete));
      return this.#clp.commit(
        expected,
        at.map(({ collection }) => collection),
        at.map(({ key }) => key),
        changes.map((change) => ("put" in change ? change.put.value : null)),
      );
    });
  }

  statBlobs(hashes: readonly string[]): Promise<(number | null)[]> {
    return this.#now(() => hashes.map((hash) => this.#clp.blobLen(hash) ?? null));
  }

  async putBlob(hash: string, bytes: Uint8Array): Promise<void> {
    if ((await blobHash(bytes)) !== hash) throw new HashMismatchError(hash);
    this.#clp.putBlob(hash, bytes);
  }

  getBlob(hash: string, range?: ByteRange): Promise<Uint8Array> {
    return this.#now(() => {
      const len = this.#clp.blobLen(hash);
      if (len === undefined) throw new MissingBlobError(hash);
      const { start, end } = clampRange(range, len);
      return this.#clp.getBlob(hash, start, end);
    });
  }

  listBlobs(): Promise<BlobStat[]> {
    return this.#now(() => {
      return this.#clp.listBlobs().map((hash) => ({ hash, len: this.#clp.blobLen(hash) ?? 0 }));
    });
  }

  deleteBlobs(hashes: readonly string[]): Promise<void> {
    return this.#now(() => {
      for (const hash of hashes) this.#clp.deleteBlob(hash);
    });
  }

  /** The module answers at once; what it throws becomes a rejection. */
  #now<T>(answer: () => T): Promise<T> {
    try {
      return Promise.resolve(answer());
    } catch (error) {
      return Promise.reject(error instanceof Error ? error : new Error(String(error)));
    }
  }
}
