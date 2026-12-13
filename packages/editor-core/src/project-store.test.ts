import "fake-indexeddb/auto";

import { describe, expect, test } from "bun:test";

import cases from "../../../crates/catchlight-project/src/conformance/cases.json";
import { IndexedDbProjectLibrary, MemoryProjectLibrary } from "./project-library.js";
import { runConformance } from "./project-conformance.js";
import type { Change, LockRequests, ProjectStore } from "./project-store.js";
import {
  blobHash,
  compareKeys,
  ConflictError,
  copyProject,
  IndexedDbProjectStore,
  LockedError,
  MemoryProjectStore,
  MissingBlobError,
  ReadOnlyError,
} from "./project-store.js";

const text = (value: string) => new TextEncoder().encode(value);

for (const library of [new MemoryProjectLibrary(), new IndexedDbProjectLibrary(indexedDB, null)]) {
  test(`${library.constructor.name} reserves a new name once and never replaces a project`, async () => {
    const key = "original.clp";
    const results = await Promise.allSettled([library.create(key), library.create(key)]);
    const writers = results.flatMap((r) => r.status === "fulfilled" ? [r.value] : []);
    expect(writers).toHaveLength(1);
    writers[0]!.close();
    await expect(library.create(key)).rejects.toThrow("already exists");

    const writer = await library.open(key, "write");
    await writer.commit(0, [{ put: { collection: "a", key: "k", value: text("original") } }]);
    writer.close();
    await expect(library.create(key)).rejects.toThrow("already exists");
    const reader = await library.open(key, "read");
    expect((await reader.read([{ collection: "a" }])).records[0]?.value).toEqual(text("original"));
    reader.close();
    await library.delete(key);
  });
}

test("only the current writer can change a memory project or release its lock", async () => {
  const library = new MemoryProjectLibrary();
  const first = await library.create("model");
  const reader = await library.open("model", "read");
  await expect(reader.commit(0, [])).rejects.toBeInstanceOf(ReadOnlyError);
  const next = await library.open("model", "steal");
  await expect(first.putBlob(await blobHash(text("x")), text("x"))).rejects.toBeInstanceOf(ReadOnlyError);
  await expect(first.deleteBlobs([])).rejects.toBeInstanceOf(ReadOnlyError);
  first.close();
  await expect(library.open("model", "write")).rejects.toBeInstanceOf(LockedError);
  expect(await next.commit(0, [])).toBe(1);
  expect((await reader.read([])).revision).toBe(1);
  next.close();
  const last = await library.open("model", "write");
  next.close();
  await expect(library.open("model", "write")).rejects.toBeInstanceOf(LockedError);
  last.close();
  reader.close();
});

describe("MemoryProjectStore", () => {
  test("conforms", async () => {
    const failures = await runConformance(
      { create: () => Promise.resolve(new MemoryProjectStore()), reopen: (s) => Promise.resolve(s) },
      cases,
    );
    expect(failures).toEqual([]);
  });

  test("keeps its own copy of what it is given and gives out", async () => {
    const store = new MemoryProjectStore();
    const value = text("mine");
    await store.commit(0, [{ put: { collection: "a", key: "k", value } }]);
    value.fill(0);
    const first = (await store.read([{ collection: "a" }])).records[0]?.value;
    first?.fill(0);
    expect((await store.read([{ collection: "a" }])).records[0]?.value).toEqual(text("mine"));
  });
});

let made = 0;

function databases() {
  return {
    create: () => IndexedDbProjectStore.open(`conformance-${made++}`),
    reopen: (store: ProjectStore) => {
      const { name } = store as IndexedDbProjectStore;
      (store as IndexedDbProjectStore).close();
      return IndexedDbProjectStore.open(name);
    },
  };
}

describe("IndexedDbProjectStore", () => {
  test("conforms", async () => {
    expect(await runConformance(databases(), cases)).toEqual([]);
  });

  test("a view into a larger buffer is kept as its own bytes only", async () => {
    const store = await IndexedDbProjectStore.open("views");
    const memory = new Uint8Array(1 << 16).fill(7);
    const value = memory.subarray(100, 104);
    await store.commit(0, [{ put: { collection: "a", key: "k", value } }]);
    const blob = memory.subarray(200, 210);
    await store.putBlob(await blobHash(blob), blob);
    expect((await store.read([{ collection: "a" }])).records[0]?.value.buffer.byteLength).toBe(4);
    expect((await store.getBlob(await blobHash(blob))).length).toBe(10);
  });

  test("two handles writing unlocked see each other and conflict", async () => {
    const first = await IndexedDbProjectStore.open("shared", { locks: null });
    const second = await IndexedDbProjectStore.open("shared", { locks: null });
    const put = (value: string): Change => ({ put: { collection: "a", key: "k", value: text(value) } });
    await first.commit(0, [put("first")]);
    await expect(second.commit(0, [put("second")])).rejects.toBeInstanceOf(ConflictError);
    expect((await second.read([{ collection: "a" }])).records[0]?.value).toEqual(text("first"));
  });

  test("one handle writes and the rest read", async () => {
    const locks = fakeLocks();
    const put = (value: string): Change => ({ put: { collection: "a", key: "k", value: text(value) } });
    const writer = await IndexedDbProjectStore.open("locked", { locks });
    await writer.commit(0, [put("v")]);
    await expect(IndexedDbProjectStore.open("locked", { locks })).rejects.toBeInstanceOf(LockedError);

    const reader = await IndexedDbProjectStore.open("locked", { locks, mode: "read" });
    expect(reader.readOnly).toBe(true);
    expect((await reader.read([{ collection: "a" }])).records[0]?.value).toEqual(text("v"));
    await expect(reader.commit(1, [])).rejects.toBeInstanceOf(ReadOnlyError);
    await expect(reader.putBlob(await blobHash(text("x")), text("x"))).rejects.toBeInstanceOf(ReadOnlyError);
    await expect(reader.deleteBlobs(["00"])).rejects.toBeInstanceOf(ReadOnlyError);

    writer.close();
    const next = await IndexedDbProjectStore.open("locked", { locks });
    expect(await next.commit(1, [put("w")])).toBe(2);
    // Another Project's lock is its own.
    (await IndexedDbProjectStore.open("locked-other", { locks })).close();
  });

  test("a lock can be taken over, and the handle that had it reads from then on", async () => {
    const locks = fakeLocks();
    const first = await IndexedDbProjectStore.open("stolen", { locks });
    await first.commit(0, []);
    const second = await IndexedDbProjectStore.open("stolen", { locks, mode: "steal" });
    expect(await second.commit(1, [])).toBe(2);
    expect(first.readOnly).toBe(true);
    await expect(first.commit(2, [])).rejects.toBeInstanceOf(ReadOnlyError);
    expect((await first.read([])).revision).toBe(2);
  });
});

/** What a store uses of `navigator.locks`, for one page. */
function fakeLocks(): LockRequests {
  const holders = new Map<string, (stolen: Error) => void>();
  return {
    request(name, options, held) {
      if (holders.has(name) && !options.steal) {
        if (options.ifAvailable) return held(null);
        return Promise.reject(new Error("a fake lock does not queue"));
      }
      holders.get(name)?.(new DOMException("the lock was stolen", "AbortError"));
      return new Promise<void>((resolve, reject) => {
        const mine = (stolen: Error) => reject(stolen);
        holders.set(name, mine);
        void held({ name }).then(() => {
          if (holders.get(name) === mine) holders.delete(name);
          resolve();
        });
      });
    },
  };
}

test("a copy holds what its source held, and is not made over a project", async () => {
  const from = new MemoryProjectStore();
  await from.commit(0, [
    { put: { collection: "a", key: "k", value: text("v") } },
    { put: { collection: "b", key: "k", value: text("w") } },
  ]);
  await from.commit(1, [{ delete: { collection: "b", key: "k" } }]);
  const blob = text("blob");
  await from.putBlob(await blobHash(blob), blob);

  const to = await IndexedDbProjectStore.open("copied");
  expect(await copyProject(from, to)).toBe(1);
  expect(await to.collections()).toEqual(["a"]);
  expect((await to.read([{ collection: "a" }])).records[0]?.value).toEqual(text("v"));
  expect(await to.getBlob(await blobHash(blob))).toEqual(blob);
  await expect(copyProject(from, to)).rejects.toBeInstanceOf(ConflictError);
});

test("a copy discovers new collections again if records change after listing", async () => {
  const from = new MemoryProjectStore();
  const put = (collection: string, value: string) => ({ put: { collection, key: "k", value: text(value) } });
  await from.commit(0, [put("a", "old"), put("gone", "old")]);
  const list = from.collections.bind(from);
  from.collections = async () => {
    const names = await list();
    from.collections = list;
    await from.commit(1, [put("a", "new"), put("b", "new"), { delete: { collection: "gone", key: "k" } }]);
    return names;
  };
  const to = new MemoryProjectStore();
  await copyProject(from, to);
  expect(await to.collections()).toEqual(["a", "b"]);
  const queries = [{ collection: "a" }, { collection: "b" }];
  expect((await to.read(queries)).records).toEqual((await from.read(queries)).records);
});

test("a copy refuses a persistently changing source before publishing any records", async () => {
  const from = new MemoryProjectStore();
  const to = new MemoryProjectStore();
  let commits = 0;
  from.listBlobs = async () => {
    if (commits >= 2) throw new Error("retried more than once");
    await from.commit(commits++, []);
    return [];
  };
  await expect(copyProject(from, to)).rejects.toBeInstanceOf(ConflictError);
  expect(commits).toBe(2);
  expect((await to.read([])).revision).toBe(0);
});

test("a blob removed during a copy cannot leak into the retried project", async () => {
  const from = new MemoryProjectStore();
  const to = new MemoryProjectStore();
  const bytes = text("removed");
  const hash = await blobHash(bytes);
  await from.putBlob(hash, bytes);
  const get = from.getBlob.bind(from);
  from.getBlob = async (key) => {
    const value = await get(key);
    await from.commit(0, []);
    await from.deleteBlobs([key]);
    return value;
  };
  await expect(copyProject(from, to)).rejects.toBeInstanceOf(MissingBlobError);
  expect((await to.read([])).revision).toBe(0);
});

test("a runner fails a store that keeps deleted records", async () => {
  class KeepsDeleted extends MemoryProjectStore {
    override commit(expected: number, changes: readonly Change[]): Promise<number> {
      return super.commit(expected, changes.filter((change) => "put" in change));
    }
  }
  const failures = await runConformance(
    { create: () => Promise.resolve(new KeepsDeleted()), reopen: (s) => Promise.resolve(s) },
    cases,
  );
  expect(failures.some((failure) => failure.includes("what was read"))).toBe(true);
});

test("compareKeys orders as UTF-8 bytes do", () => {
  const keys = ["😀", "", "é", "b", "a", "", "ab", "￿", "𐀀"];
  const utf8 = (key: string) => Buffer.from(key, "utf8");
  expect([...keys].sort(compareKeys)).toEqual([...keys].sort((a, b) => Buffer.compare(utf8(a), utf8(b))));
});
