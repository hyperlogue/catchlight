import { describe, expect, test } from "bun:test";

import { Editor, fileKey, opensLayers, opensModel } from "./editor.js";
import { FakeEditor, fakeWasm, readStructure, ScriptedBackend } from "./fakes.js";
import { InTabBackend } from "./in-tab.js";
import { MemoryStorage } from "./storage.js";

async function inTab(): Promise<{
  editor: Editor;
  wasm: FakeEditor;
  storage: MemoryStorage;
  module: ReturnType<typeof fakeWasm>;
}> {
  const module = fakeWasm();
  const wasm = new module.module.CatchlightEditor() as FakeEditor;
  const storage = new MemoryStorage();
  const editor = await Editor.create(module.module, new InTabBackend(wasm, storage));
  return { editor, wasm, storage, module };
}

describe("snapshot utilities", () => {
  async function sourceSession() {
    const backend = new ScriptedBackend();
    const editor = await Editor.create(fakeWasm().module, backend);
    const source = await editor.attachSession({ session: 1, title: "source", file: null, dirty: true, rev: 7, node_count: 1 });
    return { editor, backend, source };
  }

  test("fork is guarded by the source revision and has an independent replica at zero", async () => {
    const { editor, backend, source } = await sourceSession();
    backend.replies.set("session_fork", { body: { result: "session_fork", session: 2, source: { session: 1, rev: 7 } }, rev: 0 });
    const fork = await editor.forkSession(source, "candidate");
    expect(backend.sent.at(-1)).toEqual({ cmd: "session_fork", session: 1, if_rev: 7, name: "candidate" });
    expect(fork.id).toBe(2);
    expect(fork.getRevision()).toBe(0);
    expect(fork.tree().id).toBe("root");
    expect(fork.replica).not.toBe(source.replica);
    expect(source.getRevision()).toBe(7);
    expect(editor.session(2)).toBe(fork);
    editor.close();
  });

  test("export preserves bytes and receipt without saving or advancing the source", async () => {
    const { editor, backend, source } = await sourceSession();
    const bytes = new Uint8Array([1, 2, 3]);
    backend.replies.set("model_export", { body: { result: "model_export", format: "clm", byte_length: 3, sha256: "a".repeat(64) }, rev: 7, payload: bytes });
    const exported = await editor.exportSession(source);
    expect(exported).toEqual({ bytes, format: "clm", byte_length: 3, sha256: "a".repeat(64), rev: 7 });
    expect(backend.sent).toEqual([{ cmd: "model_export", session: 1, if_rev: 7 }]);
    expect(backend.attached).toEqual([[]]);
    expect(source.getRevision()).toBe(7);
    expect(backend.feeds).toHaveLength(1);
    editor.close();
  });

  test("export refuses a truncated payload instead of handing out an incomplete model", async () => {
    const { editor, backend, source } = await sourceSession();
    backend.replies.set("model_export", { body: { result: "model_export", format: "clm", byte_length: 3, sha256: "a".repeat(64) }, rev: 7, payload: new Uint8Array([1]) });
    await expect(editor.exportSession(source)).rejects.toMatchObject({ code: "bad_reply" });
    editor.close();
  });
});

describe("opening models", () => {
  test("a new session is already readable when it is handed over", async () => {
    const { editor } = await inTab();

    const session = await editor.newSession("akari");

    // Fed before handover: a panel's first read must not see an empty model.
    expect(session.tree().id).toBe("root");
    expect(session.getRevision()).toBe(0);
    expect(editor.session(session.id)).toBe(session);
  });

  test("concurrent attaches share a replica and closing stops both callers", async () => {
    const backend = new ScriptedBackend();
    const editor = await Editor.create(fakeWasm().module, backend);
    let release!: () => void;
    backend.hold = new Promise<void>((resolve) => { release = resolve; });
    const info = { session: 1, title: "model", file: null, dirty: false, rev: 0, node_count: 1 };
    const first = editor.attachSession(info);
    const second = editor.attachSession(info);
    release();
    const [a, b] = await Promise.all([first, second]);
    await editor.closeSession(info.session);
    expect(a === b).toBe(true);
    expect(a.closed && b.closed).toBe(true);
    editor.close();
  });

  test("a failed shared attachment can be retried", async () => {
    const backend = new ScriptedBackend();
    const editor = await Editor.create(fakeWasm().module, backend);
    const info = { session: 1, title: "model", file: null, dirty: false, rev: 0, node_count: 1 };
    backend.failFeed = "structure unavailable";
    const results = await Promise.allSettled([editor.attachSession(info), editor.attachSession(info)]);
    expect(results.map((result) => result.status)).toEqual(["rejected", "rejected"]);
    const session = await editor.attachSession(info);
    expect(session.tree().id).toBe("root");
    editor.close();
  });

  test("an edit is readable the moment its promise settles", async () => {
    const { editor } = await inTab();
    const session = await editor.newSession();

    const body = await session.send({ cmd: "node_add", parent: "root", kind: "part", name: "hair" });
    const node = body.result === "node" ? body.node : "";

    const children = session.tree().children.map((child) => child.id);
    expect(children).toEqual([node]);
    expect(session.getRevision()).toBe(1);
  });

  test("opening reads the store", async () => {
    const { editor, storage, wasm } = await inTab();
    await storage.write("project/akari.clm", new TextEncoder().encode("a model"));

    wasm.written.set("project/akari.clm", new TextEncoder().encode("a model"));
    const session = await editor.openSession("project/akari.clm");

    expect(session.id).toBe(1);
    expect(wasm.requests.map((request) => request.cmd)).toEqual(["session_open"]);
  });

  test("a file the page holds creates its populated session atomically", async () => {
    const { editor, storage, wasm } = await inTab();
    const bytes = new TextEncoder().encode("a model");

    const session = await editor.openFile(bytes, "Akari Final.clm");

    expect(session.id).toBe(1);
    expect(wasm.requests.map((r) => r.cmd)).toEqual(["session_create"]);
    expect(wasm.requests[0]).toMatchObject({ cmd: "session_create", name: "Akari_Final.clm" });
    expect(wasm.attached[0]).toEqual({ model: bytes });
    expect(wasm.writtenKeys()).toEqual([]);
    expect(await storage.list()).toEqual([]);
  });

  test("layers are read once, then rigged with their options and art", async () => {
    const { editor, wasm } = await inTab();
    const file = (name: string) => new File([name], name);
    const encoded = (text: string) => new TextEncoder().encode(text);

    const layers = await editor.readLayers([file("notes.png"), file("head.png"), file("Akari.psd")]);
    expect(layers.title).toBe("Akari");
    expect(wasm.requests).toEqual([]);
    const options = { blush: false, hair_shadow: true, clothing_shadows: true, tune_hair: false };
    await editor.importLayers({ ...layers, closedEyes: encoded("shut") }, options);

    expect(wasm.requests).toMatchObject([
      { cmd: "session_create", name: "Akari.clm", source: { format: "see_through", options } },
    ]);
    expect(wasm.attached[0]).toEqual({
      psd: encoded("Akari.psd"),
      head: encoded("head.png"),
      closed_eyes: encoded("shut"),
    });
  });

  test("files with no layers among them are refused", async () => {
    const { editor, wasm } = await inTab();

    await expect(editor.readLayers([new File(["art"], "art.png")])).rejects.toThrow("colour PSD");
    expect(wasm.requests).toEqual([]);
  });

  test("a model among dropped files is found, and layers are told from loose artwork", () => {
    const file = (name: string) => new File([], name);
    expect(opensModel([file("art.png"), file("akari.clm")])?.name).toBe("akari.clm");
    expect(opensModel([file("akari.psd")])).toBeUndefined();
    expect(opensLayers([file("akari.psd")])).toBe(true);
    expect(opensLayers([file("art.png")])).toBe(false);
  });

  test("a file in an older format opens with what reading it changed", async () => {
    const { editor, wasm } = await inTab();
    wasm.migrated.push("Removed spine \"Hair\" (hair).");

    const old = await editor.openFile(new TextEncoder().encode("a model"), "old.clm");
    const current = await editor.openFile(new TextEncoder().encode("a model"), "new.clm");

    expect(old.openWarnings).toEqual(["Removed spine \"Hair\" (hair)."]);
    expect(current.openWarnings).toEqual([]);
  });

  test("a session opened elsewhere carries what reading it changed into the list and the attach", async () => {
    const { editor, wasm } = await inTab();
    wasm.migrated.push("Removed spine \"Hair\" (hair).");
    wasm.handle(JSON.stringify({ id: 900, cmd: "session_create", name: "launched" }));
    await editor.newSession("current");

    const [launched, current] = await editor.listSessions();
    expect(launched!.warnings).toEqual(["Removed spine \"Hair\" (hair)."]);
    expect(current!.warnings).toBeUndefined();
    expect((await editor.attachSession(launched!)).openWarnings).toEqual(["Removed spine \"Hair\" (hair)."]);
    expect((await editor.attachSession(current!)).openWarnings).toEqual([]);
  });

  test("importing reads the manifest here and attaches every texture it names", async () => {
    const { editor, storage, wasm } = await inTab();
    const manifest = new TextEncoder().encode(
      JSON.stringify({ textures: [{ id: "a", path: "tex0.png" }, { id: "b", path: "tex1.png" }] }),
    );
    const tex0 = new TextEncoder().encode("a texture");
    const tex1 = new TextEncoder().encode("another");
    await storage.write("rig/model.json", manifest);
    await storage.write("rig/tex0.png", tex0);
    await storage.write("rig/tex1.png", tex1);

    const session = await editor.importManifest("rig/model.json");

    expect(session.id).toBe(1);
    expect(wasm.requests.map((r) => r.cmd)).toEqual(["session_create"]);
    expect(wasm.attached[0]).toEqual({
      manifest,
      "texture:tex0.png": tex0,
      "texture:tex1.png": tex1,
    });
    expect(wasm.writtenKeys()).toEqual([]);
  });

  test("opening a file twice is two models", async () => {
    const { editor, wasm } = await inTab();

    await editor.openFile(new TextEncoder().encode("a model"), "akari.clm");
    expect(wasm.writtenKeys()).toEqual([]);

    const second = await editor.openFile(new TextEncoder().encode("a newer model"), "akari.clm");
    expect(second.id).toBe(2);
    expect(wasm.writtenKeys()).toEqual([]);
  });

  test("saving keeps the session in a project, and exporting leaves a model in the store", async () => {
    const { editor, storage } = await inTab();
    const session = await editor.newSession();

    expect(await editor.saveSession(session, "out/akari.clp")).toBe("out/akari.clp");
    expect(await editor.saveSession(session)).toBe("out/akari.clp");
    expect(await storage.list()).toEqual([]);

    expect(await editor.exportClm(session, "out/akari.clm")).toBe("out/akari.clm");
    expect(await storage.list()).toEqual(["out/akari.clm"]);
    expect((await editor.listSessions())[0]?.file).toBe("out/akari.clp");
  });

  test("an exported model reads back as the bytes the editor wrote", async () => {
    const { editor, wasm } = await inTab();
    const session = await editor.newSession("akari");

    const key = await editor.exportClm(session, "akari.clm");
    const bytes = await editor.readFile(key);

    // The store's copy, not a re-serialization here.
    if (!bytes) throw new Error("the store handed back nothing");
    expect(readStructure(bytes).title).toBe(wasm.snapshot(session.id).title);
    await expect(editor.readFile("nowhere.clm")).rejects.toThrow("nowhere.clm");
  });

  test("closing a model frees its replica and tells the list", async () => {
    const { editor, wasm, module } = await inTab();
    const session = await editor.newSession("akari");
    let changes = 0;
    const off = editor.onSessionsChanged(() => {
      changes += 1;
    });

    await editor.closeSession(session.id);

    expect(wasm.requests.map((request) => request.cmd)).toEqual(["session_create", "session_close"]);
    expect(await editor.listSessions()).toEqual([]);
    expect(editor.session(session.id)).toBeUndefined();
    expect(module.replicas[0]?.freed).toBe(true);
    expect(changes).toBe(1);
    off();

    wasm.handle(JSON.stringify({ id: 99, cmd: "session_create", name: "from an agent" }));
    wasm.drainEvents();
    const [info] = await editor.listSessions();
    if (!info) throw new Error("the editor listed no sessions");
    await editor.closeSession(info.session);
    expect(await editor.listSessions()).toEqual([]);
  });

  test("a model that moved reaches onSessionsChanged too", async () => {
    const { editor } = await inTab();
    const session = await editor.newSession();
    let changes = 0;
    const off = editor.onSessionsChanged(() => {
      changes += 1;
    });

    // A list refreshed only on open and close would show a model clean forever.
    await session.send({ cmd: "node_add", parent: "root", kind: "part", name: "hair" });
    expect(changes).toBe(1);
    off();
  });

  test("a session an agent opened can be followed by id", async () => {
    const { editor, wasm } = await inTab();
    wasm.handle(JSON.stringify({ id: 99, cmd: "session_create", name: "from an agent" }));
    wasm.drainEvents();

    const [info] = await editor.listSessions();
    if (!info) throw new Error("the editor listed no sessions");
    const session = await editor.attachSession(info);

    expect(session.id).toBe(info.session);
    expect(session.tree().id).toBe("root");
    expect(await editor.attachSession(info)).toBe(session);
  });

  test("a model opened anywhere reaches onSessionsChanged", async () => {
    const { editor } = await inTab();
    let changes = 0;
    const off = editor.onSessionsChanged(() => {
      changes += 1;
    });

    await editor.newSession();
    expect(changes).toBe(1);

    off();
    await editor.newSession();
    expect(changes).toBe(1);
  });
});

describe("viewports and lifetime", () => {
  test("a viewport draws the session it was attached to", async () => {
    const { editor, module } = await inTab();
    const session = await editor.newSession();

    await editor.attach(session, {} as HTMLCanvasElement);
    session.setParam("param-1", 0.5);

    const view = module.viewports[0];
    expect(module.viewports).toHaveLength(1);
    expect(view?.invalidated).toBe(1);
  });

  test("a model opens with no device at all", async () => {
    const { editor, module } = await inTab();
    const session = await editor.newSession();

    expect(module.gpu.acquires).toBe(0);
    expect(session.tree().id).toBe("root");
  });

  test("the first canvas acquires the device, and the second shares it", async () => {
    const { editor, module } = await inTab();
    const session = await editor.newSession();
    const first = { id: "first" } as unknown as HTMLCanvasElement;
    const second = { id: "second" } as unknown as HTMLCanvasElement;

    const [a, b] = await Promise.all([
      editor.attach(session, first),
      editor.attach(session, second),
    ]);

    // One device for two same-tick mounts. On the fallback tier it must come
    // from the first canvas, the one it can present into.
    expect(module.gpu.acquires).toBe(1);
    expect(module.gpu.acquiredFrom).toEqual([first]);
    expect(module.viewports).toHaveLength(2);
    expect(a).not.toBe(b);
  });

  test("an acquisition that failed is tried again, not remembered", async () => {
    const { editor, module } = await inTab();
    const session = await editor.newSession();
    module.failNextAcquire = "this browser needs WebGPU or WebGL2";

    await expect(editor.attach(session, {} as HTMLCanvasElement)).rejects.toThrow(
      "this browser needs WebGPU or WebGL2",
    );

    const canvas = { id: "second" } as unknown as HTMLCanvasElement;
    await editor.attach(session, canvas);
    expect(module.gpu.acquiredFrom).toEqual([canvas]);
    expect(module.viewports).toHaveLength(1);
  });

  test("closing frees every replica, the device and the backend", async () => {
    const { editor, module, wasm } = await inTab();
    const session = await editor.newSession();
    await editor.newSession();
    await editor.attach(session, {} as HTMLCanvasElement);

    editor.close();

    expect(module.replicas.map((replica) => replica.freed)).toEqual([true, true]);
    expect(module.gpu.freed).toBe(true);
    expect(wasm.freed).toBe(true);
  });

  test("closing an editor that never drew anything frees no device", async () => {
    const { editor, module, wasm } = await inTab();
    await editor.newSession();

    editor.close();

    expect(module.gpu.freed).toBe(false);
    expect(wasm.freed).toBe(true);
  });
});

describe("what the editor says about itself", () => {
  test("there is no graphics tier until a canvas has asked for a device", async () => {
    const { editor, module } = await inTab();
    const session = await editor.newSession();
    module.gpu.tierName = "webgl2";

    expect(editor.gpuTier()).toBeUndefined();

    let told = 0;
    const off = editor.onGpuChanged(() => (told += 1));
    await editor.attach(session, {} as HTMLCanvasElement);

    expect(editor.gpuTier()).toBe("webgl2");
    expect(told).toBe(1);

    await editor.attach(session, {} as HTMLCanvasElement);
    expect(told).toBe(1);
    off();
  });
});

describe("file keys", () => {
  test("keeps the last segment and the extension, and nothing else", () => {
    expect(fileKey("models/Akari Final.clm")).toBe("Akari_Final.clm");
    expect(fileKey("a/b/c/rig.inx")).toBe("rig.inx");
    expect(fileKey("...")).toBe("untitled.clm");
    expect(fileKey("")).toBe("untitled.clm");
  });
});
