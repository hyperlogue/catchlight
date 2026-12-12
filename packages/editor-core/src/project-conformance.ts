/**
 * What every [`ProjectStore`] must do. The cases are
 * `crates/catchlight-project/src/conformance/cases.json`, the file the Rust
 * stores are held to, and are run here as its runner there runs them.
 */

import type { Change, ProjectRecord, ProjectStore, Query } from "./project-store.js";
import { blobHash, ConflictError, HashMismatchError, MissingBlobError } from "./project-store.js";

export interface ConformanceHarness {
  /** A new, empty store. */
  create(): Promise<ProjectStore>;
  /** `store` as a later visit to the page finds it. */
  reopen(store: ProjectStore): Promise<ProjectStore>;
}

/** A string for its UTF-8, hex, or the bytes `i % 251` over a range of `i`. */
type Bytes = string | { hex: string } | { pattern: [number, number] };

type ChangeSpec = { put: [string, string, Bytes] } | { delete: [string, string] };

type Step =
  | { op: "read"; queries: Query[]; revision: number; records: [string, string, Bytes][] }
  | { op: "collections"; collections: string[] }
  | { op: "commit"; expected: number; changes: ChangeSpec[]; revision?: number; conflict?: number }
  | { op: "put_blob"; bytes: Bytes; claim?: Bytes }
  | { op: "stat_blobs"; blobs: Bytes[]; lens: (number | null)[] }
  | { op: "get_blob"; blob: Bytes; range?: [number, number]; bytes?: Bytes }
  | { op: "list_blobs"; blobs: Bytes[] }
  | { op: "delete_blobs"; blobs: Bytes[] }
  | { op: "reopen" };

interface Case {
  name: string;
  steps: Step[];
}

/** Runs every case on a store of its own, and returns what failed. */
export async function runConformance(harness: ConformanceHarness, cases: unknown): Promise<string[]> {
  const failures: string[] = [];
  for (const { name, steps } of cases as Case[]) {
    let at = 0;
    try {
      let store = await harness.create();
      for (const step of steps) {
        at++;
        store = step.op === "reopen" ? await harness.reopen(store) : (await run(step, store), store);
      }
    } catch (error) {
      failures.push(`${name}: step ${at}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  return failures;
}

function bytesOf(spec: Bytes): Uint8Array {
  if (typeof spec === "string") return new TextEncoder().encode(spec);
  if ("hex" in spec) {
    return Uint8Array.from(spec.hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
  }
  const [start, end] = spec.pattern;
  return Uint8Array.from({ length: end - start }, (_, i) => (start + i) % 251);
}

function hashOf(spec: Bytes): Promise<string> {
  return blobHash(bytesOf(spec));
}

async function shown(bytes: Uint8Array): Promise<string> {
  if (bytes.length > 64) return `${bytes.length} bytes hashing to ${await blobHash(bytes)}`;
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function shownRecord({ collection, key, value }: ProjectRecord): Promise<string> {
  return `${collection}/${JSON.stringify(key)} = ${await shown(value)}`;
}

function same(what: string, got: unknown, want: unknown): void {
  const [g, w] = [JSON.stringify(got), JSON.stringify(want)];
  if (g !== w) throw new Error(`${what} is ${g}, not ${w}`);
}

async function run(step: Exclude<Step, { op: "reopen" }>, store: ProjectStore): Promise<void> {
  switch (step.op) {
    case "read": {
      const got = await store.read(step.queries);
      same("the revision", got.revision, step.revision);
      const want = step.records.map(([collection, key, value]) => {
        return shownRecord({ collection, key, value: bytesOf(value) });
      });
      same("what was read", await Promise.all(got.records.map(shownRecord)), await Promise.all(want));
      return;
    }
    case "collections":
      same("the collections", await store.collections(), step.collections);
      return;
    case "commit": {
      const changes = step.changes.map((change): Change => {
        if ("delete" in change) {
          return { delete: { collection: change.delete[0], key: change.delete[1] } };
        }
        const [collection, key, value] = change.put;
        return { put: { collection, key, value: bytesOf(value) } };
      });
      let got: number;
      try {
        got = await store.commit(step.expected, changes);
      } catch (error) {
        if (!(error instanceof ConflictError) || step.conflict === undefined) throw error;
        same("the revision asked for", error.expected, step.expected);
        same("the revision in the way", error.actual, step.conflict);
        return;
      }
      if (step.conflict !== undefined) throw new Error(`committed as ${got}, not refused`);
      same("the new revision", got, step.revision);
      return;
    }
    case "put_blob": {
      const bytes = bytesOf(step.bytes);
      if (step.claim === undefined) {
        const writing = store.putBlob(await blobHash(bytes), bytes);
        // The caller may reuse its buffer as soon as the store takes the bytes.
        bytes.fill(0);
        return writing;
      }
      const claim = await hashOf(step.claim);
      try {
        await store.putBlob(claim, bytes);
      } catch (error) {
        if (!(error instanceof HashMismatchError)) throw error;
        same("the hash refused", error.hash, claim);
        return;
      }
      throw new Error("kept under a hash that is not its own");
    }
    case "stat_blobs":
      same("the lengths", await store.statBlobs(await Promise.all(step.blobs.map(hashOf))), step.lens);
      return;
    case "get_blob": {
      const hash = await hashOf(step.blob);
      const range = step.range && { start: step.range[0], end: step.range[1] };
      let got: Uint8Array;
      try {
        got = await store.getBlob(hash, range);
      } catch (error) {
        if (!(error instanceof MissingBlobError) || step.bytes !== undefined) throw error;
        same("the blob missing", error.hash, hash);
        return;
      }
      if (step.bytes === undefined) throw new Error(`returned ${await shown(got)}, not missing`);
      same("the bytes", await shown(got), await shown(bytesOf(step.bytes)));
      return;
    }
    case "list_blobs": {
      const want = await Promise.all(
        step.blobs.map(async (blob) => ({ hash: await hashOf(blob), len: bytesOf(blob).length })),
      );
      want.sort((a, b) => (a.hash < b.hash ? -1 : 1));
      same("the blobs", await store.listBlobs(), want);
      return;
    }
    case "delete_blobs":
      return store.deleteBlobs(await Promise.all(step.blobs.map(hashOf)));
  }
}
