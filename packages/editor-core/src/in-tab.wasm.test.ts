import { expect, test } from "bun:test";

import { InTabBackend } from "./in-tab.js";
import { MemoryProjectLibrary } from "./project-library.js";
import { MemoryStorage } from "./storage.js";
import { clpBuilt, loadClp } from "./test/clp-module.js";
import { loadWasm as load, wasmBuilt as built } from "./test/wasm-module.js";

test.skipIf(!built || !clpBuilt)("an explicit save upgrades an untouched legacy project once", async () => {
  const { CatchlightEditor } = await load();
  const projects = new MemoryProjectLibrary();
  const tab = new InTabBackend(new CatchlightEditor(), new MemoryStorage(), { projects, clp: loadClp });
  try {
    const file = Bun.file(new URL("../../../tests/projects/single-model-v1.clp", import.meta.url));
    const opened = await tab.library.importClp(new Uint8Array(await file.arrayBuffer()), "old.clp");
    if (opened.body.result !== "session") throw new Error("not a session");
    const store = projects.stores.get("old.clp")!;
    await tab.flush();
    expect((await store.read([])).revision).toBe(1);
    const session = opened.body.session;
    const commit = store.commit.bind(store);
    store.commit = () => Promise.reject(new Error("storage full"));
    await expect(tab.send({ cmd: "session_save", session, path: null })).rejects.toMatchObject({
      code: "io",
      message: "storage full",
    });
    expect((await store.read([])).revision).toBe(1);
    store.commit = commit;
    await tab.send({ cmd: "session_save", session, path: null });
    expect((await store.read([])).revision).toBe(2);
    await tab.send({ cmd: "session_save", session, path: "old.clp" });
    expect((await store.read([])).revision).toBe(2);
  } finally {
    tab.close();
  }
});

test.skipIf(!built || !clpBuilt)(
  "a session kept from its first edit leaves the tab as a .clp file and comes back from one",
  async () => {
    const { CatchlightEditor } = await load();
    const tab = (projects = new MemoryProjectLibrary()) =>
      new InTabBackend(new CatchlightEditor(), new MemoryStorage(), {
        projects,
        saveAfter: { quietMs: 0, longestMs: 0 },
        clp: loadClp,
      });
    const sessions = async (backend: InTabBackend) => {
      const { body } = await backend.send({ cmd: "session_list" });
      if (body.result !== "sessions") throw new Error("not a session list");
      return body.sessions;
    };
    const exported = async (backend: InTabBackend, id: number, rev: number) =>
      (await backend.sendWith({ cmd: "model_export", session: id, if_rev: rev }, [])).payload!;

    const first = tab();
    const created = await first.send({ cmd: "session_create", name: "akari" });
    if (created.body.result !== "session") throw new Error("not a session");
    const id = created.body.session;
    expect(await first.library.list()).toEqual([]);
    await first.send({ cmd: "node_add", session: id, parent: "root", kind: "group", name: "a", node: null });
    expect(await first.library.list()).toEqual(["akari.clp"]);
    const [kept] = await sessions(first);
    expect(kept).toMatchObject({ file: "akari.clp", dirty: false });
    const model = await exported(first, id, kept!.rev);

    const file = await first.library.exportClp("akari.clp");
    expect(new TextDecoder().decode(file.subarray(0, 15))).toBe("SQLite format 3");

    const library = new MemoryProjectLibrary();
    const create = library.create.bind(library);
    library.create = async (key) => {
      const store = await create(key);
      store.commit = () => Promise.reject(new Error("the disk is full"));
      return store;
    };
    const full = tab(library);
    await expect(full.library.importClp(file, "akari.clp")).rejects.toMatchObject({ code: "io" });
    expect(await full.library.list()).toEqual([]);
    full.close();

    const second = tab();
    const opened = await second.library.importClp(file, "akari.clp");
    if (opened.body.result !== "session") throw new Error("not a session");
    const [imported] = await sessions(second);
    expect(imported).toMatchObject({ title: "akari", file: "akari.clp", dirty: false });
    expect(await exported(second, opened.body.session, imported!.rev)).toEqual(model);
    await expect(second.library.importClp(new Uint8Array([1, 2, 3]), "junk.clp")).rejects.toMatchObject({
      code: "io",
    });
    expect(await second.library.list()).toEqual(["akari.clp"]);
    for (const backend of [first, second]) backend.close();
  },
);

test.skipIf(!built || !clpBuilt)(
  "a project download waits for its own save and retries with all the edits still in the tab",
  async () => {
    const { CatchlightEditor } = await load();
    const tab = (projects = new MemoryProjectLibrary()) =>
      new InTabBackend(new CatchlightEditor(), new MemoryStorage(), {
        projects,
        saveAfter: { quietMs: 60_000, longestMs: 60_000 },
        clp: loadClp,
      });
    const projects = new MemoryProjectLibrary();
    const live = tab(projects);
    const reopened = tab();
    const sessions = async (backend: InTabBackend) => {
      const { body } = await backend.send({ cmd: "session_list" });
      if (body.result !== "sessions") throw new Error("not a session list");
      return body.sessions;
    };
    const add = (session: number, name: string) =>
      live.send({ cmd: "node_add", session, parent: "root", kind: "group", name, node: null });
    const create = async (name: string) => {
      const { body } = await live.send({ cmd: "session_create", name });
      if (body.result !== "session") throw new Error("not a session");
      await add(body.session, "saved");
      return body.session;
    };
    try {
      const session = await create("one");
      await create("two");
      const store = projects.stores.get("one.clp")!;
      const commit = store.commit.bind(store);
      store.commit = () => Promise.reject(new Error("disk full"));
      await add(session, "pending");
      await expect(live.library.exportClp("one.clp")).rejects.toThrow(/one\.clp.*disk full/);
      expect((await live.library.exportClp("two.clp")).byteLength).toBeGreaterThan(0);
      expect((await sessions(live))[0]).toMatchObject({ dirty: true, node_count: 3, save_problem: "disk full" });

      // The model alone can still leave the tab while its Project cannot be saved.
      await live.send({ cmd: "clm_export", session, path: "copy.clm" });
      await reopened.sendWith({ cmd: "session_create", name: "copy", source: { format: "clm" } }, [
        ["model", (await live.readFile("copy.clm"))!],
      ]);
      expect((await sessions(reopened))[0]?.node_count).toBe(3);
      expect((await sessions(live))[0]?.dirty).toBe(true);

      store.commit = commit;
      const file = await live.library.exportClp("one.clp");
      expect((await sessions(live))[0]?.dirty).toBe(false);
      await reopened.library.importClp(file, "one.clp");
      expect((await sessions(reopened))[1]).toMatchObject({ file: "one.clp", dirty: false, node_count: 3 });
    } finally {
      live.close();
      reopened.close();
    }
  },
);

test.skipIf(!built)("a failed first placement recovers both edits under an unused name", async () => {
  const { CatchlightEditor } = await load();
  const projects = new MemoryProjectLibrary();
  const tab = () => new InTabBackend(new CatchlightEditor(), new MemoryStorage(), { projects });
  const first = tab();
  const second = tab();
  const reopened = tab();
  const create = async (backend: InTabBackend) => {
    const { body } = await backend.send({ cmd: "session_create", name: "draft" });
    if (body.result !== "session") throw new Error("not a session");
    return (name: string) =>
      backend.send({ cmd: "node_add", session: body.session, parent: "root", kind: "group", node: null, name });
  };
  const info = async (backend: InTabBackend) => {
    const { body } = await backend.send({ cmd: "session_list" });
    if (body.result !== "sessions") throw new Error("not a session list");
    return body.sessions[0]!;
  };
  try {
    const edit = await create(first);
    const add = await create(second);
    const reserve = projects.create.bind(projects);
    projects.create = () => Promise.reject(new Error("storage full"));
    await edit("before");
    expect(await info(first)).toMatchObject({ file: null, dirty: true, save_problem: "storage full" });
    projects.create = reserve;
    await add("another tab");
    await edit("after");
    expect(await info(first)).toMatchObject({ file: "draft-2.clp", dirty: false });
    first.close();
    await reopened.send({ cmd: "session_open", path: "draft-2.clp" });
    expect(await info(reopened)).toMatchObject({ node_count: 3, dirty: false });
    expect(await info(second)).toMatchObject({ file: "draft.clp", node_count: 2, dirty: false });
  } finally {
    for (const backend of [first, second, reopened]) backend.close();
  }
});

test.skipIf(!built)("the tab exports textures as they are and refuses to compress them", async () => {
  const { CatchlightEditor } = await load();
  const backend = new InTabBackend(new CatchlightEditor(), new MemoryStorage());
  try {
    const created = await backend.send({ cmd: "session_create", name: "akari" });
    if (created.body.result !== "session") throw new Error("not a session");
    const session = created.body.session;
    await backend.send({ cmd: "clm_export", session, path: "a.clm", textures: { kind: "original" } });
    expect(await backend.readFile("a.clm")).toBeDefined();
    for (const textures of [{ kind: "webp_auto" }, { kind: "webp", quality: 90 }, { kind: "webp_lossless" }] as const) {
      const refusal = { code: "native_only", message: expect.stringContaining("cannot compress textures") };
      await expect(backend.send({ cmd: "clm_export", session, path: "b.clm", textures })).rejects.toMatchObject(refusal);
      await expect(
        backend.sendWith({ cmd: "model_export", session, if_rev: 0, textures }, []),
      ).rejects.toMatchObject(refusal);
    }
  } finally {
    backend.close();
  }
});

test.skipIf(!built)(
  "the real editor's project is saved by the tab as it is edited, and opens again in another",
  async () => {
    const { CatchlightEditor } = await load();
    const library = new MemoryProjectLibrary();
    const tab = () =>
      new InTabBackend(new CatchlightEditor(), new MemoryStorage(), {
        projects: library,
        saveAfter: { quietMs: 0, longestMs: 0 },
      });
    const session = async (backend: InTabBackend) => {
      const { body } = await backend.send({ cmd: "session_list" });
      if (body.result !== "sessions") throw new Error("not a session list");
      return body.sessions[0]!;
    };
    const add = (backend: InTabBackend, id: number, name: string) =>
      backend.send({ cmd: "node_add", session: id, parent: "root", kind: "group", name, node: null });
    const exported = async (backend: InTabBackend, id: number, rev: number) =>
      (await backend.sendWith({ cmd: "model_export", session: id, if_rev: rev }, [])).payload!;

    const first = tab();
    const created = await first.send({ cmd: "session_create", name: "akari" });
    if (created.body.result !== "session") throw new Error("not a session");
    const id = created.body.session;
    await add(first, id, "a");
    expect(await session(first)).toMatchObject({ file: "akari.clp", dirty: false });
    const store = library.stores.get("akari.clp")!;
    expect((await store.read([])).revision).toBe(1);

    await add(first, id, "b");
    expect((await session(first)).dirty).toBe(true);
    await first.send({ cmd: "session_save", session: id, path: "akari.clp" });
    expect((await session(first)).dirty).toBe(false);
    expect((await store.read([])).revision).toBe(2);
    const kept = await exported(first, id, (await session(first)).rev);

    // Another tab reads it while this one writes it.
    const second = tab();
    const opened = await second.send({ cmd: "session_open", path: "akari.clp" });
    if (opened.body.result !== "session") throw new Error("not a session");
    const reading = await session(second);
    expect(reading).toMatchObject({ title: "akari", read_only: { why: "open_elsewhere" } });
    expect(await exported(second, opened.body.session, reading.rev)).toEqual(kept);
    await expect(add(second, opened.body.session, "c")).rejects.toMatchObject({ code: "read_only" });

    // And writes it once this one has closed it.
    await first.send({ cmd: "session_close", session: id });
    const again = await second.send({ cmd: "session_open", path: "akari.clp", unlocked: true });
    if (again.body.result !== "session") throw new Error("not a session");
    expect((await session(second)).read_only).toBeUndefined();
    await add(second, again.body.session, "c");
    await second.flush();
    expect((await store.read([])).revision).toBe(3);
    for (const backend of [first, second]) backend.close();
  },
);
