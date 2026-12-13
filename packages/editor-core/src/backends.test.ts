import { describe, expect, test } from "bun:test";

import { ProtocolError, readReply } from "./backend.js";
import { ConnectedBackend } from "./connected.js";
import type { Event } from "./protocol.gen.js";
import {
  emptyDoc,
  FakeEditor,
  FakeReplica,
  FakeSocket,
  fakeFetch,
  httpResponse,
  structureBytes,
} from "./fakes.js";
import { InTabBackend } from "./in-tab.js";
import { MemoryProjectLibrary } from "./project-library.js";
import { MemoryStorage, NotFoundError } from "./storage.js";

function tick(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

describe("in-tab", () => {
  test("dispatches an event before the send that produced it resolves", async () => {
    const editor = new FakeEditor();
    const backend = new InTabBackend(editor, new MemoryStorage());
    const order: string[] = [];
    backend.onEvent((event: Event) => order.push(event.event));

    const reply = await backend.send({ cmd: "session_create", name: "akari" });
    order.push("resolved");

    // A caller waiting on the reply's revision needs this event's feed in flight.
    expect(order).toEqual(["sessions_changed", "resolved"]);
    expect(reply.body).toEqual({ result: "session", session: 1 });
    expect(reply.rev).toBe(0);
  });

  test("bytes go with the command that uses them, under the name it declares", async () => {
    const editor = new FakeEditor();
    const backend = new InTabBackend(editor, new MemoryStorage());
    await backend.send({ cmd: "session_create", name: null });
    const bytes = new TextEncoder().encode("a model");

    const reply = await backend.sendWith({ cmd: "session_create", name: null, source: { format: "clm" } }, [
      ["model", bytes],
    ]);

    expect(reply.body).toMatchObject({ result: "session" });
    expect(editor.attached.at(-1)).toEqual({ model: bytes });
    expect(editor.writtenKeys()).toEqual([]);
  });

  test("a byte-bearing command sent through `send` never reaches the editor", async () => {
    const editor = new FakeEditor();
    const backend = new InTabBackend(editor, new MemoryStorage());
    await backend.send({ cmd: "session_create", name: null });
    const before = editor.requests.length;

    await expect(
      backend.send({ cmd: "session_create", name: null, source: { format: "clm" } }),
    ).rejects.toBeInstanceOf(ProtocolError);

    expect(editor.requests).toHaveLength(before);
  });

  test("a model export drains what the editor wrote into the store", async () => {
    const editor = new FakeEditor();
    const storage = new MemoryStorage();
    const backend = new InTabBackend(editor, storage);
    await backend.send({ cmd: "session_create", name: null });

    const reply = await backend.send({ cmd: "clm_export", session: 1, path: "out/akari.clm" });

    expect(reply.body).toEqual({ result: "saved", path: "out/akari.clm" });
    expect(await storage.list()).toEqual(["out/akari.clm"]);
    // Drained: a map never emptied holds every texture twice.
    expect(editor.writtenKeys()).toEqual([]);
  });

  test("an export drains the files it wrote beside the one it named", async () => {
    const editor = new FakeEditor();
    const storage = new MemoryStorage();
    const backend = new InTabBackend(editor, storage);
    await backend.send({ cmd: "session_create", name: null });

    await backend.send({ cmd: "manifest_export", session: 1, path: "out/model.json" });

    expect(await storage.list()).toEqual(["out/model.json", "tex0.png"]);
    expect(editor.writtenKeys()).toEqual([]);
  });

  test("an export that staged no bytes is an error, not a silent no-op", async () => {
    const editor = new FakeEditor();
    const backend = new InTabBackend(editor, new MemoryStorage());
    await backend.send({ cmd: "session_create", name: null });
    editor.handle = ((requestJson: string) => {
      const { id } = JSON.parse(requestJson) as { id: number };
      return JSON.stringify({ reply: "ok", id, rev: 1, body: { result: "saved", path: "ghost.clm" } });
    }) as FakeEditor["handle"];

    await expect(backend.send({ cmd: "clm_export", session: 1, path: "ghost.clm" })).rejects.toMatchObject({
      code: "bad_reply",
    });
  });

  const kept = (library = new MemoryProjectLibrary()) => {
    const editor = new FakeEditor();
    const backend = new InTabBackend(editor, new MemoryStorage(), {
      projects: library,
      saveAfter: { quietMs: 0, longestMs: 0 },
    });
    return { editor, backend, library };
  };
  const listed = async (backend: InTabBackend) => {
    const { body } = await backend.send({ cmd: "session_list" });
    if (body.result !== "sessions") throw new Error("not a session list");
    return body.sessions;
  };
  const revision = async (library: MemoryProjectLibrary, key: string) =>
    (await library.stores.get(key)!.read([])).revision;
  const edit = (backend: InTabBackend) =>
    backend.send({ cmd: "node_add", session: 1, parent: "root", kind: "group", name: null, node: null });

  test("a session given a project key is saved there, then again as it is edited", async () => {
    const { backend, library } = kept();
    await backend.send({ cmd: "session_create", name: null });
    await expect(backend.send({ cmd: "session_save", session: 1, path: null })).rejects.toMatchObject({
      code: "no_save_path",
    });

    const reply = await backend.send({ cmd: "session_save", session: 1, path: "akari.clp" });
    expect(reply.body).toEqual({ result: "saved", path: "akari.clp" });
    expect(await library.list()).toEqual(["akari.clp"]);
    expect(await revision(library, "akari.clp")).toBe(1);
    expect((await listed(backend))[0]).toMatchObject({ file: "akari.clp", dirty: false });

    await edit(backend);
    expect((await listed(backend))[0]?.dirty).toBe(true);
    // Nobody asks: the edit is saved in its own time.
    await new Promise((resolve) => setTimeout(resolve, 5));
    await backend.flush();
    expect(await revision(library, "akari.clp")).toBe(2);
    expect((await listed(backend))[0]?.dirty).toBe(false);

    // Asking saves first, so the editor finds nothing left to wait for.
    await edit(backend);
    await backend.send({ cmd: "session_save", session: 1, path: null });
    expect(await revision(library, "akari.clp")).toBe(3);
    backend.close();
  });

  test("a rejected save leaves the session free to choose a new name and releases unused names", async () => {
    const { backend, library } = kept();
    const original = await library.create("taken.clp");
    await original.commit(0, []);
    original.close();
    await backend.send({ cmd: "session_create", name: null });
    await expect(backend.send({ cmd: "session_save", session: 1, path: "taken.clp" }))
      .rejects.toThrow("already exists");
    expect(await revision(library, "taken.clp")).toBe(1);
    expect((await listed(backend))[0]?.file).toBeNull();
    await expect(backend.send({ cmd: "session_save", session: 42, path: "free.clp" })).rejects.toThrow();
    expect(await library.list()).toEqual(["taken.clp"]);
    await backend.send({ cmd: "session_save", session: 1, path: "free.clp" });
    expect((await listed(backend))[0]?.file).toBe("free.clp");
    backend.close();
  });

  test("a failed first placement stays unsaved and retries only on an edit or explicit save", async () => {
    for (const retry of ["edit", "save"]) {
      const { backend, library } = kept();
      const create = library.create.bind(library);
      let attempts = 0;
      library.create = () => {
        attempts++;
        return Promise.reject(new Error("storage full"));
      };
      await backend.send({ cmd: "session_create", name: "akari" });
      await edit(backend);
      expect((await listed(backend))[0]).toMatchObject({ dirty: true, file: null, save_problem: "storage full" });
      await backend.flush();
      expect(await library.list()).toEqual([]);
      expect(attempts).toBe(1);
      await expect(backend.send({ cmd: "session_close", session: 1 })).rejects.toThrow("storage full");
      library.create = create;
      if (retry === "edit") await edit(backend);
      else await backend.send({ cmd: "session_save", session: 1, path: null });
      const [info] = await listed(backend);
      expect(info).toMatchObject({ file: "akari.clp", dirty: false, node_count: retry === "edit" ? 3 : 2 });
      expect(info?.save_problem).toBeUndefined();
      expect(await revision(library, "akari.clp")).toBe(1);
      backend.close();
    }
  });

  test("two tabs that see the same free name keep their edits in different projects", async () => {
    const { backend: first, library } = kept();
    const { backend: second } = kept(library);
    for (const tab of [first, second]) await tab.send({ cmd: "session_create", name: "akari" });
    await Promise.all([edit(first), edit(second)]);
    expect(await library.list()).toEqual(["akari-2.clp", "akari.clp"]);
    const sessions = [...await listed(first), ...await listed(second)];
    expect(sessions.map((s) => s.file).sort()).toEqual(await library.list());
    for (const info of sessions) expect(info).toMatchObject({ node_count: 2, dirty: false });
    first.close();
    second.close();
  });

  test("a named save reports a refused first commit and can be retried", async () => {
    const { backend, library } = kept();
    const create = library.create.bind(library);
    library.create = async (key) => {
      const store = await create(key);
      const commit = store.commit;
      store.commit = () => {
        store.commit = commit;
        return Promise.reject(new Error("the disk is full"));
      };
      return store;
    };
    await backend.send({ cmd: "session_create", name: null });
    await expect(backend.send({ cmd: "session_save", session: 1, path: "akari.clp" }))
      .rejects.toMatchObject({ code: "io", message: "the disk is full" });
    await backend.flush();
    expect(await revision(library, "akari.clp")).toBe(1);
    backend.close();
  });

  test("a failed read releases the writer without removing the project", async () => {
    const { backend, library } = kept();
    const store = await library.create("akari.clp");
    await store.commit(0, []);
    store.close();
    const saved = library.stores.get("akari.clp")!;
    saved.read = () => Promise.reject(new Error("read failed"));
    await expect(backend.send({ cmd: "session_open", path: "akari.clp" })).rejects.toMatchObject({ code: "io" });
    expect(await library.list()).toEqual(["akari.clp"]);
    (await library.open("akari.clp", "write")).close();
    backend.close();
  });

  test("a save the store refuses is told and tried again", async () => {
    const { backend, library } = kept();
    const events: string[] = [];
    backend.onEvent((event) => events.push(event.event));
    await backend.send({ cmd: "session_create", name: null });
    await backend.send({ cmd: "session_save", session: 1, path: "akari.clp" });
    const store = library.stores.get("akari.clp")!;
    const commit = store.commit.bind(store);
    store.commit = () => Promise.reject(new Error("the disk is full"));

    await edit(backend);
    events.length = 0;
    await backend.flush();
    expect((await listed(backend))[0]).toMatchObject({ dirty: true, save_problem: "the disk is full" });
    expect(events).toContain("sessions_changed");
    await expect(backend.send({ cmd: "session_save", session: 1, path: null })).rejects.toMatchObject({ code: "io" });

    store.commit = commit;
    await backend.flush();
    expect((await listed(backend))[0]?.dirty).toBe(false);
    expect((await listed(backend))[0]?.save_problem).toBeUndefined();
    backend.close();
  });

  test("a project opens from the library, to read while another tab writes it", async () => {
    const { backend, library } = kept();
    await backend.send({ cmd: "session_create", name: null });
    await backend.send({ cmd: "session_save", session: 1, path: "akari.clp" });

    const other = kept(library).backend;
    const reading = await other.send({ cmd: "session_open", path: "akari.clp" });
    expect(reading.body).toMatchObject({ result: "session" });
    expect((await listed(other))[0]?.read_only).toEqual({ why: "open_elsewhere", holder: "another tab" });

    // Closed by the tab that wrote it, it opens to be written.
    await backend.send({ cmd: "session_close", session: 1 });
    const third = kept(library).backend;
    await third.send({ cmd: "session_open", path: "akari.clp" });
    expect((await listed(third))[0]?.read_only).toBeUndefined();
    await edit(third);
    await third.flush();
    expect(await revision(library, "akari.clp")).toBe(2);
    for (const each of [backend, other, third]) each.close();
  });

  test("the tab keeps a session from its first edit, under a name of its own", async () => {
    const library = new MemoryProjectLibrary();
    const backend = new InTabBackend(new FakeEditor(), new MemoryStorage(), {
      projects: library,
      saveAfter: { quietMs: 0, longestMs: 0 },
    });
    const add = (session: number) =>
      backend.send({ cmd: "node_add", session, parent: "root", kind: "group", name: null, node: null });
    await backend.send({ cmd: "session_create", name: "Akari" });
    expect(await backend.library.list()).toEqual([]);

    // Asked while the edit is still being given its place, the tab answers once it has one.
    const edited = add(1);
    const asked = listed(backend);
    await edited;
    expect((await asked)[0]).toMatchObject({ file: "Akari.clp", dirty: false });
    expect(await backend.library.list()).toEqual(["Akari.clp"]);
    await add(1);
    await backend.flush();
    expect(await revision(library, "Akari.clp")).toBe(2);

    await backend.send({ cmd: "session_create", name: "Akari" });
    await add(2);
    expect(await backend.library.list()).toEqual(["Akari-2.clp", "Akari.clp"]);

    await expect(backend.library.delete("Akari.clp")).rejects.toMatchObject({ code: "bad_request" });
    await backend.send({ cmd: "session_close", session: 1 });
    await backend.library.delete("Akari.clp");
    expect(await backend.library.list()).toEqual(["Akari-2.clp"]);
    await expect(backend.library.exportClp("Akari-2.clp")).rejects.toMatchObject({ code: "bad_request" });

    await expect(backend.library.rename("Akari-2.clp", "Hana")).rejects.toMatchObject({ code: "bad_request" });
    await backend.send({ cmd: "session_close", session: 2 });
    expect(await backend.library.rename("Akari-2.clp", "Hana")).toBe("Hana.clp");
    expect(await backend.library.list()).toEqual(["Hana.clp"]);
    await backend.send({ cmd: "session_open", path: "Hana.clp" });
    expect((await listed(backend))[0]).toMatchObject({ file: "Hana.clp", dirty: false });
    backend.close();
  });

  test("a key nothing is kept under does not open, and nothing is left under it", async () => {
    const { backend, library } = kept();
    await expect(backend.send({ cmd: "session_open", path: "nothing.clp" })).rejects.toMatchObject({ code: "io" });
    expect(await library.list()).toEqual([]);
  });

  test("a refusal rejects as a ProtocolError carrying its code", async () => {
    const editor = new FakeEditor();
    editor.refuse.set("edit_undo", { code: "nothing_to_undo", message: "nothing to undo" });
    const backend = new InTabBackend(editor, new MemoryStorage());

    const failure = backend.send({ cmd: "edit_undo", session: 1, if_rev: 0 });
    await expect(failure).rejects.toBeInstanceOf(ProtocolError);
    await expect(failure).rejects.toMatchObject({ code: "nothing_to_undo" });
  });

  test("a feed hands the editor's own model to the replica", async () => {
    const editor = new FakeEditor();
    const backend = new InTabBackend(editor, new MemoryStorage());
    const replica = new FakeReplica();
    await backend.send({ cmd: "session_create", name: null });
    await backend.send({ cmd: "node_add", session: 1, parent: "root", kind: "group", name: null });

    const rev = await backend.feed(replica, 1, 1);

    expect(rev).toBe(1);
    expect(replica.syncs).toEqual([1]);
    expect(replica.doc?.root.children).toHaveLength(1);
  });

  test("closing frees the editor and refuses everything after", async () => {
    const editor = new FakeEditor();
    const backend = new InTabBackend(editor, new MemoryStorage());
    backend.close();

    expect(editor.freed).toBe(true);
    await expect(backend.send({ cmd: "session_list" })).rejects.toMatchObject({ code: "closed" });
  });
});

async function connect(routes: Record<string, () => ReturnType<typeof httpResponse>> = {}) {
  FakeSocket.opened = [];
  const http = fakeFetch({
    "/token": () => httpResponse({ token: "abc123" }),
    ...routes,
  });
  const backend = await ConnectedBackend.connect("http://editor.local/", {
    fetch: http.fetch,
    socket: (url) => new FakeSocket(url),
  });
  const socket = FakeSocket.opened[0];
  if (!socket) throw new Error("no socket was opened");
  return { backend, socket, http };
}

describe("connected", () => {
  test("takes a token over HTTP and carries it into the socket URL", async () => {
    const { socket, http } = await connect();
    expect(http.calls[0]?.url).toBe("http://editor.local/token");
    expect(socket.url).toBe("ws://editor.local/ws?token=abc123");
  });

  test("a token the host already holds skips the token request", async () => {
    FakeSocket.opened = [];
    const http = fakeFetch({});
    await ConnectedBackend.connect("http://editor.local", {
      fetch: http.fetch,
      socket: (url) => new FakeSocket(url),
      token: "held",
    });
    expect(http.calls).toHaveLength(0);
    expect(FakeSocket.opened[0]?.url).toBe("ws://editor.local/ws?token=held");
  });

  test("correlates replies by id, whatever order they arrive in", async () => {
    const { backend, socket } = await connect();

    const first = backend.send({ cmd: "session_list" });
    const second = backend.send({ cmd: "session_get", session: 1 });
    const firstId = socket.request(0).id;
    const secondId = socket.request(1).id;
    expect(firstId).not.toBe(secondId);

    socket.deliver({ reply: "ok", id: secondId, rev: 4, body: { result: "empty" } });
    socket.deliver({ reply: "ok", id: firstId, body: { result: "sessions", sessions: [], instance: "a" } });

    expect(await second).toEqual({ body: { result: "empty" }, rev: 4 });
    expect(await first).toEqual({ body: { result: "sessions", sessions: [], instance: "a" } });
  });

  test("an err frame rejects its own request and nobody else's", async () => {
    const { backend, socket } = await connect();
    const failing = backend.send({ cmd: "edit_undo", session: 1, if_rev: 0 });
    const waiting = backend.send({ cmd: "edit_redo", session: 1, if_rev: 0 });

    socket.deliver({
      reply: "err",
      id: socket.request(0).id,
      code: "nothing_to_undo",
      message: "nothing to undo",
    });

    await expect(failing).rejects.toMatchObject({ code: "nothing_to_undo" });
    socket.deliver({ reply: "ok", id: socket.request(1).id, rev: 2, body: { result: "empty" } });
    expect(await waiting).toMatchObject({ rev: 2 });
  });

  test("a closed socket rejects everything in flight", async () => {
    const { backend, socket } = await connect();
    const first = backend.send({ cmd: "session_list" });
    const second = backend.send({ cmd: "session_get", session: 1 });

    socket.close();

    await expect(first).rejects.toMatchObject({ code: "closed" });
    await expect(second).rejects.toMatchObject({ code: "closed" });
    await expect(backend.send({ cmd: "session_list" })).rejects.toMatchObject({ code: "closed" });
  });

  test("an event reaches the listeners", async () => {
    const { backend, socket } = await connect();
    const seen: Event[] = [];
    backend.onEvent((event) => seen.push(event));

    socket.deliver({ reply: "event", event: "model_changed", session: 3, rev: 9 });
    socket.deliver({ reply: "event", event: "sessions_changed" });

    expect(seen).toEqual([
      { event: "model_changed", session: 3, rev: 9 },
      { event: "sessions_changed" },
    ]);
  });

  test("a feed fetches exactly the textures the structure named, and applies at the header's revision", async () => {
    const doc = emptyDoc("akari");
    doc.textures = [
      { id: "tex-1", width: 8, height: 8, encoding: "png", alpha: "straight", sha256: "0".repeat(64) },
      { id: "tex-2", width: 8, height: 8, encoding: "png", alpha: "straight", sha256: "0".repeat(64) },
    ];
    const { backend, http } = await connect({
      "/sessions/1/structure": () =>
        httpResponse(structureBytes(doc), { headers: { "X-Catchlight-Rev": "12" } }),
      "/sessions/1/textures/tex-1": () => httpResponse(new Uint8Array([1])),
      "/sessions/1/textures/tex-2": () => httpResponse(new Uint8Array([2])),
    });
    const replica = new FakeReplica();
    replica.held.add("tex-1");

    const rev = await backend.feed(replica, 1, 7);

    expect(rev).toBe(12);
    expect(replica.applied.map((a) => a.rev)).toEqual([12]);
    const fetched = http.calls.map((call) => call.url).filter((url) => url.includes("/textures/"));
    expect(fetched).toEqual(["http://editor.local/sessions/1/textures/tex-2"]);
  });

  test("a feed fetches a byte extension only when its hash moved", async () => {
    const doc = emptyDoc("akari");
    doc.extensions = [
      { key: "acme.thumb", kind: "bytes", hash: "first" },
      { key: "acme.other", kind: "bytes", hash: "held" },
      { key: "acme.camera", kind: "json", value: { v: 1 } },
    ];
    const { backend, http } = await connect({
      "/sessions/1/structure": () =>
        httpResponse(structureBytes(doc), { headers: { "X-Catchlight-Rev": "3" } }),
      "/sessions/1/extensions/acme.thumb": () =>
        httpResponse(new TextEncoder().encode("first")),
    });
    const replica = new FakeReplica();
    replica.heldExtensions.set("acme.other", "held");
    replica.heldExtensions.set("acme.thumb", "stale");

    expect(await backend.feed(replica, 1, 3)).toBe(3);

    const fetched = http.calls.map((call) => call.url).filter((url) => url.includes("/extensions/"));
    // An unchanged marker costs nothing; a json extension is already inline.
    expect(fetched).toEqual(["http://editor.local/sessions/1/extensions/acme.thumb"]);
    expect(replica.heldExtensions.get("acme.thumb")).toBe("first");
  });

  test("an unrelated edit fetches no extension at all", async () => {
    const doc = emptyDoc("akari");
    doc.extensions = [{ key: "acme.thumb", kind: "bytes", hash: "held" }];
    const { backend, http } = await connect({
      "/sessions/1/structure": () =>
        httpResponse(structureBytes(doc), { headers: { "X-Catchlight-Rev": "9" } }),
    });
    const replica = new FakeReplica();
    replica.heldExtensions.set("acme.thumb", "held");

    expect(await backend.feed(replica, 1, 9)).toBe(9);
    expect(http.calls.filter((call) => call.url.includes("/extensions/"))).toHaveLength(0);
  });

  test("a feed that cannot be applied rejects rather than leaving the replica half fed", async () => {
    const doc = emptyDoc("akari");
    doc.textures = [{ id: "tex-1", width: 8, height: 8, encoding: "png", alpha: "straight", sha256: "0".repeat(64) }];
    const { backend } = await connect({
      "/sessions/1/structure": () =>
        httpResponse(structureBytes(doc), { headers: { "X-Catchlight-Rev": "3" } }),
      "/sessions/1/textures/tex-1": () => httpResponse({ error: "gone" }, { status: 500 }),
    });

    await expect(backend.feed(new FakeReplica(), 1, 3)).rejects.toMatchObject({ code: "feed" });
  });

  test("a structure with no revision header is refused", async () => {
    const { backend } = await connect({
      "/sessions/1/structure": () => httpResponse(structureBytes(emptyDoc("akari"))),
    });
    await expect(backend.feed(new FakeReplica(), 1, 1)).rejects.toMatchObject({ code: "feed" });
  });

  test("feeds for one session never overlap, and coalesce to the newest", async () => {
    let served = 0;
    const doc = emptyDoc("akari");
    const { backend, http } = await connect({
      "/sessions/1/structure": () => {
        served += 1;
        return httpResponse(structureBytes(doc), {
          headers: { "X-Catchlight-Rev": String(served + 1) },
        });
      },
    });
    const replica = new FakeReplica();

    const feeds = [backend.feed(replica, 1, 2), backend.feed(replica, 1, 3), backend.feed(replica, 1, 4)];
    await Promise.all(feeds);
    await tick();

    expect(http.calls.filter((call) => call.url.endsWith("/structure"))).toHaveLength(2);
    expect(replica.rev()).toBe(3);
  });

  test("a byte-bearing command is one multipart post, with the bearer", async () => {
    const { backend, http } = await connect({
      "/request": () =>
        httpResponse({ reply: "ok", id: 1, rev: 4, body: { result: "session", session: 1 } }),
    });

    const reply = await backend.sendWith({ cmd: "session_create", name: null, source: { format: "clm" } }, [
      ["model", new TextEncoder().encode("a model")],
    ]);

    expect(reply.body).toEqual({ result: "session", session: 1 });
    expect(reply.rev).toBe(4);
    const post = http.calls.find((call) => call.url.endsWith("/request"));
    expect(post?.init?.method).toBe("POST");
    expect(post?.init?.headers?.Authorization).toBe("Bearer abc123");
    const form = post?.init?.body as FormData;
    expect(form.get("request")).toContain('"cmd":"session_create"');
    expect(form.get("model")).toBeInstanceOf(Blob);
  });

  test("a reply that carries bytes hands them back beside it", async () => {
    const png = new Uint8Array([137, 80, 78, 71]);
    const { backend } = await connect({
      "/request": () =>
        httpResponse(png, {
          headers: {
            "X-Catchlight-Reply": JSON.stringify({
              reply: "ok",
              id: 1,
              rev: 2,
              body: { result: "preview", preview: { width: 8, height: 8 } },
            }),
          },
        }),
    });

    const reply = await backend.sendWith(
      { cmd: "preview_render", session: 1, pose: [], size: [8, 8], camera: null },
      [],
    );

    expect(reply.body).toEqual({ result: "preview", preview: { width: 8, height: 8 } });
    expect(reply.payload).toEqual(png);
  });

  test("a byte-bearing command never goes near the socket", async () => {
    const { backend, socket } = await connect();
    const before = socket.sent.length;

    await expect(
      backend.send({ cmd: "session_create", name: null, source: { format: "clm" } }),
    ).rejects.toBeInstanceOf(ProtocolError);

    expect(socket.sent).toHaveLength(before);
  });
});

test("a refusal retains the revision, failing operation and structured limit", () => {
  const limit = { resource: "reply_bytes", limit: 4096, requested: 8192 };
  try {
    readReply(JSON.stringify({ reply: "err", id: 1, code: "limit_exceeded", message: "reply too large", rev: 7, op_index: 2, limit }), "edit_validate");
    throw new Error("The refusal was accepted.");
  } catch (error) {
    expect(error).toBeInstanceOf(ProtocolError);
    expect(error).toMatchObject({ code: "limit_exceeded", rev: 7, op_index: 2, limit });
  }
});
