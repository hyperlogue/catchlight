/** Where model bytes live in the browser. Keys use `/` to separate segments. */

export interface Storage {
  read(key: string): Promise<Uint8Array>;
  write(key: string, bytes: Uint8Array): Promise<void>;
  /** Every key, sorted. `prefix` filters by string prefix, not by directory. */
  list(prefix?: string): Promise<string[]>;
  /** Removing a missing key is not an error. */
  delete(key: string): Promise<void>;
}

export class NotFoundError extends Error {
  readonly key: string;
  constructor(key: string) {
    super(`no stored value for ${JSON.stringify(key)}`);
    this.name = "NotFoundError";
    this.key = key;
  }
}

export class MemoryStorage implements Storage {
  #entries = new Map<string, Uint8Array>();

  read(key: string): Promise<Uint8Array> {
    const bytes = this.#entries.get(key);
    return bytes ? Promise.resolve(bytes) : Promise.reject(new NotFoundError(key));
  }

  write(key: string, bytes: Uint8Array): Promise<void> {
    this.#entries.set(key, bytes);
    return Promise.resolve();
  }

  list(prefix = ""): Promise<string[]> {
    return Promise.resolve([...this.#entries.keys()].filter((k) => k.startsWith(prefix)).sort());
  }

  delete(key: string): Promise<void> {
    this.#entries.delete(key);
    return Promise.resolve();
  }
}
