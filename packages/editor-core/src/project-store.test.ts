import "fake-indexeddb/auto";

import { describe, expect, test } from "bun:test";

import cases from "../../../crates/catchlight-project/src/conformance/cases.json";
import { runConformance } from "./project-conformance.js";
import type { Change, ProjectStore } from "./project-store.js";
import {
  blobHash,
  compareKeys,
  ConflictError,
  copyProject,
  IndexedDbProjectStore,
  MemoryProjectStore,
} from "./project-store.js";

const text = (value: string) => new TextEncoder().encode(value);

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

  test("two handles on one database see each other and conflict", async () => {
    const first = await IndexedDbProjectStore.open("shared");
    const second = await IndexedDbProjectStore.open("shared");
    const put = (value: string): Change => ({ put: { collection: "a", key: "k", value: text(value) } });
    await first.commit(0, [put("first")]);
    await expect(second.commit(0, [put("second")])).rejects.toBeInstanceOf(ConflictError);
    expect((await second.read([{ collection: "a" }])).records[0]?.value).toEqual(text("first"));
  });
});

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
