import "fake-indexeddb/auto";

import { expect, test } from "bun:test";
import cases from "../../../crates/catchlight-project/src/conformance/cases.json";
import { ClpProjectStore } from "./clp.js";
import { runConformance } from "./project-conformance.js";
import { blobHash, copyProject, IndexedDbProjectStore } from "./project-store.js";
import { clpBuilt as built, loadClp as load } from "./test/clp-module.js";

const text = (value: string) => new TextEncoder().encode(value);

test.skipIf(!built)("ClpProjectStore conforms across its bytes", async () => {
  const module = await load();
  const failures = await runConformance(
    {
      create: () => Promise.resolve(ClpProjectStore.empty(module)),
      reopen: (store) => {
        const bytes = (store as ClpProjectStore).toBytes();
        (store as ClpProjectStore).close();
        return Promise.resolve(ClpProjectStore.fromBytes(module, bytes));
      },
    },
    cases,
  );
  expect(failures).toEqual([]);
});

test.skipIf(!built)("a project leaves the tab as a .clp and comes back from one", async () => {
  const module = await load();
  const kept = await IndexedDbProjectStore.open("clp-leaves");
  await kept.commit(0, [
    { put: { collection: "model.node", key: "root", value: text("a node") } },
    { put: { collection: "meta", key: "format", value: new Uint8Array([0xa1]) } },
  ]);
  const picture = new Uint8Array(3 << 20).fill(9);
  await kept.putBlob(await blobHash(picture), picture);

  const leaving = ClpProjectStore.empty(module);
  await copyProject(kept, leaving);
  const file = leaving.toBytes();
  leaving.close();
  expect(new TextDecoder().decode(file.subarray(0, 15))).toBe("SQLite format 3");

  const arriving = ClpProjectStore.fromBytes(module, file);
  const back = await IndexedDbProjectStore.open("clp-arrives");
  await copyProject(arriving, back);
  arriving.close();
  expect(await back.collections()).toEqual(["meta", "model.node"]);
  expect((await back.read([{ collection: "model.node" }])).records[0]?.value).toEqual(text("a node"));
  expect(await back.getBlob(await blobHash(picture), { start: 2 << 20, end: (2 << 20) + 4 })).toEqual(
    new Uint8Array(4).fill(9),
  );
});

test.skipIf(!built)("bytes that are not a .clp are refused", async () => {
  const module = await load();
  expect(() => ClpProjectStore.fromBytes(module, text("not a database at all"))).toThrow();
});
