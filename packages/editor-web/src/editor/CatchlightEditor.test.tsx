
import "./test/setup.js";

import { describe, expect, test } from "bun:test";
import { Editor, InTabBackend, MemoryProjectLibrary, MemoryStorage } from "@catchlight/editor-core";
import type { InTabOptions } from "@catchlight/editor-core";
import { Icon } from "../lib/index.js";
import { fakeWasm } from "@catchlight/editor-core/fakes";
import type {
  FakeEditor,
  FakeGpu,
  FakeModule,
  FakeReplica,
  FakeViewport,
} from "@catchlight/editor-core/fakes";
import { act } from "react";
import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";

import { CatchlightEditor } from "./CatchlightEditor.js";

/** What the editor answers for a format-5 file with 100 spines: one line per kind of change. */
const HUNDRED_SPINES = [
  'Removed 100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more: this version of Catchlight has no spine nodes.',
  'The art beneath 100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more, no longer bends. The 100 nodes directly beneath them moved up, each to its nearest ancestor that remains.',
  'Dropped 100 bindings on 100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more; their params stay in the model.',
  '"Bead 0" (bead-0), "Bead 1" (bead-1), "Bead 2" (bead-2) and 97 more could not keep their exact placement, because a removed spine\'s rotation and uneven scale combine into a skew; they were placed as close as possible.',
  '100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more, were disabled, so their children are now disabled.',
];

describe("the assembled editor", () => {
  test("comes up empty and then shows the model the editor lists", async () => {
    const stop = stubObservers();
    const editor = await fakeEditor();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    expect(view.querySelector(".catchlight")).not.toBeNull();
    expect(view.querySelector("[data-catchlight-toolbar]")).not.toBeNull();
    expect(save(view).disabled).toBe(true);
    expect(view.querySelector("[data-catchlight-stage][data-empty]")).not.toBeNull();

    await run(() => editor.newSession("akari"));
    await settle();

    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(1);
    expect(view.querySelector("[data-catchlight-viewport]")).not.toBeNull();
    expect(view.querySelector("[data-catchlight-node-tree]")).not.toBeNull();
    expect(save(view).disabled).toBe(false);
    expect(text(view, "[data-catchlight-status]")).toContain("akari");

    await unmount();
    editor.close();
    stop();
  });

  test("a command that opens a dialog replaces the palette with it", async () => {
    const stop = stubObservers();
    const editor = await fakeEditor();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    await run(() => view.querySelector<HTMLElement>('[aria-label="Catchlight home"]')?.click());
    const command = [...view.querySelectorAll<HTMLElement>('[role="option"]')].find((option) =>
      option.textContent?.includes("Import from layers"),
    );
    await run(() => command?.click());
    await settle();

    expect(view.querySelector("[data-catchlight-palette]")).toBeNull();
    expect(view.querySelector("[data-catchlight-import]")).not.toBeNull();

    await unmount();
    editor.close();
    stop();
  });

  test("an import that finishes during a mesh edit leaves the edit open", async () => {
    const stop = stubObservers();
    const editor = await fakeEditor();
    const session = await editor.newSession("akari");
    await session.send({ cmd: "node_add", parent: "root", kind: "part", name: "body" });
    let disposed = false;
    const draft = {
      view: () =>
        JSON.stringify({
          mesh: { verts: [], uvs: [], indices: [] },
          constraints: [],
          texture_rect: [0, 0, 1, 1],
          texture: "art",
          dirty: true,
          can_undo: true,
          can_redo: false,
        }),
      dirty: () => true,
      free: () => void (disposed = true),
    };
    session.replica.meshDraft = () => draft as unknown as ReturnType<typeof session.replica.meshDraft>;
    let finish = () => {};
    const held = new Promise<void>((resolve) => (finish = resolve));
    const importLayers = editor.importLayers.bind(editor);
    editor.importLayers = async (layers, options) => {
      await held;
      return importLayers(layers, options);
    };
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();
    await run(() =>
      view
        .querySelector<HTMLElement>(
          '[data-catchlight-node][data-node$="part-1"] [data-catchlight-node-label]',
        )
        ?.click(),
    );

    await run(() => view.querySelector<HTMLElement>('[aria-label="Catchlight home"]')?.click());
    const command = [...view.querySelectorAll<HTMLElement>('[role="option"]')].find((option) =>
      option.textContent?.includes("Import from layers"),
    );
    await run(() => command?.click());
    const input = view.querySelector<HTMLInputElement>('[data-catchlight-import] input[accept=".psd"]')!;
    const psd = new File([new Uint8Array([1])], "Other.psd");
    Object.defineProperty(input, "files", { value: [psd], configurable: true });
    await run(() => void input.dispatchEvent(new Event("change", { bubbles: true })));
    await run(() => new Promise((resolve) => setTimeout(resolve, 50)));
    for (const label of ["Mouth shapes", "Closed eyes"]) {
      const select = view.querySelector<HTMLSelectElement>(`select[aria-label="${label}"]`)!;
      await run(() => {
        select.value = "none";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      });
    }
    await run(() => button(view, "[data-catchlight-import] button[data-primary]").click());
    await run(() => button(view, '[aria-label="Close dialog"]').click());
    await run(() =>
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "m", bubbles: true })),
    );
    expect(view.querySelector("[data-catchlight-mesh-canvas]")).not.toBeNull();

    finish();
    // The in-tab backend holds a rig back on a timer of its own, so one fixed wait races it.
    const sessions = () => view.querySelectorAll("[data-catchlight-session]");
    for (let i = 0; i < 100 && sessions().length < 2; i += 1) {
      await run(() => new Promise((resolve) => setTimeout(resolve, 10)));
    }
    expect(sessions()).toHaveLength(2);
    expect(view.querySelector("[data-catchlight-mesh-canvas]")).not.toBeNull();
    expect(disposed).toBe(false);
    expect(text(view, "[data-catchlight-toast]")).toContain("ready in its own tab");

    await unmount();
    editor.close();
    stop();
  });

  test("C opens the review tab aimed at the selection", async () => {
    const stop = stubObservers();
    const editor = await fakeEditor();
    const session = await editor.newSession("akari");
    await session.send({ cmd: "node_add", parent: "root", kind: "part", name: "body" });
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();
    expect(view.querySelector("[data-catchlight-review]")).toBeNull();

    await run(() =>
      view
        .querySelector<HTMLButtonElement>(
          '[data-catchlight-node][data-node$="part-1"] [data-catchlight-node-label]',
        )
        ?.click(),
    );
    await run(() => document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "c", bubbles: true })));
    await settle();

    expect(view.querySelector("[data-catchlight-review-tab][data-active]")).not.toBeNull();
    expect(
      view.querySelector("[data-catchlight-review-composer] textarea")?.getAttribute("aria-label"),
    ).toBe("Comment on body");

    await unmount();
    editor.close();
    stop();
  });

  test("a saved version opens read-only in place of the model, never as a tab of its own", async () => {
    const stop = stubObservers();
    const { editor, wasm } = await fakeStack();
    const session = await editor.newSession("akari");
    await session.send({ cmd: "node_add", parent: "root", kind: "part", name: "body" });
    await session.sendVersion({ cmd: "version_save", label: "baseline", author: { role: "human" } });
    await session.sendReview({
      cmd: "review_thread_add",
      target: { kind: "model" },
      author: { role: "agent", id: "claude:1", name: "claude" },
      body: "Saved the baseline.",
      pose: [],
      images: [],
      version: 1,
    });
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();
    expect(text(view, "[data-catchlight-version-trigger]")).toContain("Current");
    const saves = wasm.requests.filter((r) => r.cmd === "session_save").length;

    await run(() =>
      document.body.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ß", code: "KeyS", ctrlKey: true, altKey: true, bubbles: true }),
      ),
    );
    await settle();
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Version label");
    expect(wasm.requests.filter((r) => r.cmd === "session_save")).toHaveLength(saves);

    await run(() => button(view, "[data-catchlight-review-tab]").click());
    await settle();
    await run(() => button(view, "button[data-catchlight-version-chip]").click());
    await settle();
    await settle();

    const viewed = [...wasm.viewing.keys()];
    expect(viewed).toHaveLength(1);
    expect(text(view, "[data-catchlight-version-banner]")).toContain("Viewing v1 · baseline");
    expect(view.querySelector("[data-catchlight-workspace][data-viewing]")).not.toBeNull();
    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(1);
    expect(save(view).disabled).toBe(true);
    expect(view.querySelector('[data-catchlight-panel="left"]')?.hasAttribute("inert")).toBe(true);
    // The review panel stays on the live model's threads.
    expect(view.querySelectorAll("[data-catchlight-review-thread]")).toHaveLength(1);

    await run(() => button(view, "[data-catchlight-version-back]").click());
    await settle();
    expect(view.querySelector("[data-catchlight-version-banner]")).toBeNull();
    expect(wasm.viewing.size).toBe(0);
    expect(save(view).disabled).toBe(false);

    await unmount();
    editor.close();
    stop();
  });

  test("a node is selected in the tree and a param is a named slider", async () => {
    const stop = stubObservers();
    const editor = await fakeEditor();
    const session = await editor.newSession("akari");
    await session.send({
      cmd: "node_add",
      parent: "root",
      kind: "part",
      name: "body",
    });
    await session.send({
      cmd: "param_add",
      name: "head:yaw",
      min: -1,
      max: 1,
      default: 0,
    });

    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    const label = view.querySelector<HTMLButtonElement>(
      '[data-catchlight-node][data-node$="part-1"] [data-catchlight-node-label]',
    );
    expect(label?.textContent).toBe("body");
    await run(() => label?.click());
    await settle();

    expect(view.querySelector("[data-catchlight-node][data-selected]")).not.toBeNull();
    expect(text(view, "[data-catchlight-status]")).toContain("selected");

    expect(text(view, "[data-catchlight-param-name]")).toContain("head:yaw");
    await run(() => button(view, '[aria-label="Edit head:yaw"]').click());
    const name = view.querySelector<HTMLInputElement>("[data-catchlight-param-rename]");
    expect(name?.value).toBe("head:yaw");
    const slider = view.querySelector<HTMLInputElement>("[data-catchlight-param-slider]");
    expect(slider?.min).toBe("-1");
    expect(slider?.max).toBe("1");

    await unmount();
    editor.close();
    stop();
  });

  test("the dock's Controls, Expressions and Animations tabs show the official extensions", async () => {
    const stop = stubObservers();
    const editor = await fakeEditor();
    const session = await editor.newSession("akari");
    await session.send({ cmd: "param_add", name: "Jaw", min: 0, max: 1, default: 0 });
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    expect(dockTabs(view)).toEqual(["Params", "Bindings", "Controls", "Expressions", "Animations", "Scene"]);
    await run(() => dockTab(view, "Controls").click());
    await settle();
    expect(dockTab(view, "Controls").hasAttribute("data-active")).toBe(true);
    expect(view.querySelector("[data-catchlight-dock-body] [data-catchlight-controls-panel]")).not.toBeNull();
    expect(view.querySelectorAll("[data-catchlight-control-card]").length).toBeGreaterThan(0);

    await run(() => dockTab(view, "Expressions").click());
    await settle();
    expect(view.querySelector("[data-catchlight-controls-panel]")).toBeNull();
    expect(view.querySelector("[data-catchlight-dock-body] [data-catchlight-expressions-panel]")).not.toBeNull();

    await run(() => dockTab(view, "Animations").click());
    await settle();
    expect(view.querySelector("[data-catchlight-dock-body] [data-catchlight-animations-panel]")).not.toBeNull();

    await unmount();
    editor.close();
    stop();
  });

  test("a clip started in Animations is stopped from the dock header on another tab", async () => {
    const stop = stubObservers();
    const { editor, wasm } = await fakeStack();
    const session = await editor.newSession("akari");
    wasm.docs.get(session.id)!.clips = [
      { name: "wave", timestep: 0.1, length: 10, lead_in: null, lead_out: null, lanes: [] },
    ];
    await session.send({ cmd: "param_add", name: "Jaw", min: 0, max: 1, default: 0 });
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();
    expect(view.querySelector("[data-catchlight-clip-stop]")).toBeNull();

    await run(() => dockTab(view, "Animations").click());
    await run(() => button(view, "[aria-label='Play wave']").click());
    await settle();
    await run(() => dockTab(view, "Params").click());
    await settle();
    expect(view.querySelector("[data-catchlight-animations-panel]")).toBeNull();
    const header = button(view, "[data-catchlight-dock-actions] [data-catchlight-clip-stop]");
    expect(header.textContent).toBe("Stop wave");

    await run(() => header.click());
    await settle();
    expect(session.playing()).toBeUndefined();
    expect(view.querySelector("[data-catchlight-clip-stop]")).toBeNull();

    await unmount();
    editor.close();
    stop();
  });

  test("record mode keeps the dock to params and keypoints", async () => {
    const stop = stubObservers();
    const editor = await fakeEditor();
    await editor.newSession("akari");
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();
    await run(() => dockTab(view, "Controls").click());
    await run(() => button(view, "[title='Record parameter keypoints (R)']").click());
    await settle();
    expect(dockTabs(view)).toEqual(["Params", "Keypoints"]);
    expect(view.querySelector("[data-catchlight-controls-panel]")).toBeNull();

    await unmount();
    editor.close();
    stop();
  });

  test("the toolbar frames the model, and the status line says where this is", async () => {
    const stop = stubObservers();
    const { editor, viewports } = await fakeStack();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    expect(fit(view).disabled).toBe(true);

    const session = await run(() => editor.newSession("akari"));
    await settle();
    expect(fit(view).disabled).toBe(false);

    expect(text(view, "[data-catchlight-backend]")).toBe("in-tab");
    expect(text(view, "[data-catchlight-tier]")).toBe("webgpu");

    // Off the origin, so the default camera cannot pass.
    (session.replica as FakeReplica).box = [10, 20, 12, 24];
    await run(() => fit(view).click());
    await settle();

    const drawn = viewports[viewports.length - 1];
    expect(drawn?.camera?.[0]).toBe(11);
    expect(drawn?.camera?.[1]).toBe(22);
    expect(drawn?.camera?.[2]).toBeGreaterThan(0);

    await unmount();
    editor.close();
    stop();
  });

  test("New opens a model, Save As downloads it, and closing the last one empties the screen", async () => {
    const stop = stubObservers();
    const download = stubDownload();
    const { editor, wasm } = await fakeStack();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    await run(() => button(view, "[data-catchlight-new]").click());
    await settle();
    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(1);
    expect(text(view, "[data-catchlight-status]")).toContain("untitled");
    expect(text(view, "[data-catchlight-save-state]")).toBe("No changes");
    await run(() =>
      Array.from(view.querySelectorAll<HTMLButtonElement>("button"))
        .find((b) => b.textContent === "Save as…")
        ?.click(),
    );

    const input = view.querySelector<HTMLInputElement>("[data-catchlight-save-as]");
    const form = view.querySelector<HTMLFormElement>("[data-catchlight-file-save]");
    if (!input || !form) throw new Error("no save-as form in the dialog");
    input.value = "copy";
    await run(() => form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    await settle();
    await settle();

    expect(wasm.requests.find((request) => request.cmd === "clm_export")).toMatchObject({
      path: "copy.clm",
    });
    expect(download.names).toEqual(["copy.clm"]);
    expect(text(view, "[data-catchlight-notice]")).toBe("Downloaded copy.clm");

    await run(() => button(view, "[data-catchlight-session-close]").click());
    await settle();
    await settle();

    expect(wasm.requests.map((request) => request.cmd)).toContain("session_close");
    expect(view.querySelector("[data-catchlight-stage][data-empty]")).not.toBeNull();
    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(0);
    expect(save(view).disabled).toBe(true);

    await unmount();
    editor.close();
    download.restore();
    stop();
  });

  test("a tab that keeps its own projects saves an edited model itself, offers the file, and lists it to reopen", async () => {
    const stop = stubObservers();
    const download = stubDownload();
    const { editor } = await fakeStack({
      projects: new MemoryProjectLibrary(),
      saveAfter: { quietMs: 0, longestMs: 0 },
    });
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    await run(() => button(view, "[data-catchlight-new]").click());
    await settle();
    expect(save(view).textContent).toBe("Save model");
    const [info] = await editor.listSessions();
    const session = editor.session(info!.session)!;
    await run(() => session.send({ cmd: "node_add", parent: "root", kind: "part", name: "hair" }));
    for (let turn = 0; turn < 6; turn += 1) await settle();

    expect(await editor.listProjects()).toEqual(["untitled.clp"]);
    expect(text(view, "[data-catchlight-save-state]")).toBe("All changes saved");
    expect(save(view).textContent).toBe("Download model");
    await run(() => save(view).click());
    for (let turn = 0; turn < 4; turn += 1) await settle();
    expect(download.names).toEqual(["untitled.clm"]);

    // Closing asks nothing, and the empty screen offers what was kept.
    await run(() => button(view, "[data-catchlight-session-close]").click());
    for (let turn = 0; turn < 4; turn += 1) await settle();
    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(0);
    expect(view.querySelector("dialog[open]")).toBeNull();
    const kept = Array.from(view.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
      b.textContent?.startsWith("Your projects (1)"),
    );
    if (!kept) throw new Error("the empty screen does not offer the kept project");
    await run(() => kept.click());
    await settle();
    await run(() => button(view, "[data-catchlight-project-open]").click());
    for (let turn = 0; turn < 6; turn += 1) await settle();
    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(1);
    expect(view.querySelector("[data-catchlight-project-list]")).toBeNull();
    expect((await editor.listSessions())[0]).toMatchObject({ file: "untitled.clp", dirty: false });

    await unmount();
    editor.close();
    download.restore();
    stop();
  });

  test("a failed first save offers a retry without another edit", async () => {
    const stop = stubObservers();
    const projects = new MemoryProjectLibrary();
    const create = projects.create.bind(projects);
    projects.create = () => Promise.reject(new Error("storage full"));
    const { editor } = await fakeStack({ projects });
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    try {
      const session = await run(() => editor.newSession("akari"));
      await run(() => session.send({ cmd: "node_add", parent: "root", kind: "part", name: "hair" }));
      await settle();
      expect(text(view, "[data-catchlight-problem]")).toContain("storage full");
      expect(text(view, "[data-catchlight-toast] button")).toBe("Retry save");
      await run(() => button(view, "[data-catchlight-toast] button").click());
      await settle();
      expect(text(view, "[data-catchlight-toast] button")).toBe("Retry save");
      projects.create = create;
      await run(() => button(view, "[data-catchlight-toast] button").click());
      await settle();
      expect(view.querySelector("[data-catchlight-problem]")).toBeNull();
      expect((await editor.listSessions())[0]).toMatchObject({ file: "akari.clp", dirty: false });
    } finally {
      await unmount();
      editor.close();
      stop();
    }
  });

  test("retry downloads the failed project from the palette or the project list", async () => {
    const stop = stubObservers();
    const download = stubDownload();
    const editor = await fakeEditor();
    const attempts: string[] = [];
    editor.exportProject = async (key) => {
      attempts.push(key);
      if (attempts.length % 2) throw new Error(`Could not save ${key} (disk full).`);
      return new Uint8Array([1]);
    };
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    try {
      const session = await run(() => editor.newSession("akari"));
      await run(() => session.send({ cmd: "node_add", parent: "root", kind: "part", name: "hair" }));
      await settle();
      for (const [index, action] of ["Download project", "Your projects"].entries()) {
        await run(() => button(view, '[aria-label="Catchlight home"]').click());
        const option = [...view.querySelectorAll<HTMLElement>('[role="option"]')].find((item) =>
          item.textContent?.includes(action),
        );
        if (!option) throw new Error(`Missing ${action} in ${text(view, "[data-catchlight-palette]")}`);
        await run(() => option.click());
        await settle();
        if (action === "Your projects") {
          await run(() => button(view, '[aria-label="Download akari as a .clp file"]').click());
          await settle();
        }
        expect(text(view, "[data-catchlight-problem]")).toContain("akari.clp (disk full)");
        expect(download.names).toHaveLength(index);
        const retry = button(view, "[data-catchlight-toast] button");
        expect(retry.textContent).toBe("Retry download");
        await run(() => retry.click());
        await settle();
        expect(view.querySelector("[data-catchlight-problem]")).toBeNull();
        expect(text(view, "[data-catchlight-notice]")).toBe("Downloaded akari.clp");
      }
      expect(attempts).toEqual(Array(4).fill("akari.clp"));
      expect(download.names).toEqual(["akari.clp", "akari.clp"]);
    } finally {
      await unmount();
      editor.close();
      download.restore();
      stop();
    }
  });

  test("a model with a hundred spines still opens with one short notice", async () => {
    const stop = stubObservers();
    const { editor, wasm } = await fakeStack();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    wasm.migrated.push(...HUNDRED_SPINES);
    await run(() => button(view, "[data-catchlight-new]").click());
    await settle();

    expect(view.querySelectorAll("[data-catchlight-toast]")).toHaveLength(1);
    expect(text(view, "[data-catchlight-notice]")).toBe(`${HUNDRED_SPINES[0]} (4 more in the Model tab.)`);

    await unmount();
    editor.close();
    stop();
  });

  test("a model the launcher opened shows its notice once when the page attaches", async () => {
    const stop = stubObservers();
    const { editor, wasm } = await fakeStack();
    wasm.migrated.push(...HUNDRED_SPINES);
    wasm.handle(JSON.stringify({ id: 900, cmd: "session_create", name: "launched" }));
    const other = await editor.newSession("other");
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();
    await settle();

    const current = () => view.querySelector("[data-catchlight-session][data-current]")?.getAttribute("data-session");
    expect(current()).toBe("1");
    expect(view.querySelectorAll("[data-catchlight-toast]")).toHaveLength(1);
    expect(text(view, "[data-catchlight-notice]")).toBe(`${HUNDRED_SPINES[0]} (4 more in the Model tab.)`);
    expect(editor.session(1)?.openWarnings).toEqual(HUNDRED_SPINES);

    await run(() => button(view, `[data-catchlight-session][data-session="${other.id}"] > button`).click());
    await settle();
    expect(current()).toBe(String(other.id));
    expect(view.querySelector("[data-catchlight-notice]")).toBeNull();
    await run(() => button(view, '[data-catchlight-session][data-session="1"] > button').click());
    await settle();
    expect(current()).toBe("1");
    expect(view.querySelector("[data-catchlight-notice]")).toBeNull();

    await unmount();
    editor.close();
    stop();
  });

  test("a model the page opened itself shows its notice once, not again on return", async () => {
    const stop = stubObservers();
    const { editor, wasm } = await fakeStack();
    const first = await editor.newSession("first");
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    wasm.migrated.push(...HUNDRED_SPINES);
    await run(() => button(view, "[data-catchlight-new]").click());
    await settle();
    await settle();
    expect(view.querySelectorAll("[data-catchlight-toast]")).toHaveLength(1);
    const opened = view.querySelector("[data-catchlight-session][data-current]")!.getAttribute("data-session");
    expect(opened).not.toBe(String(first.id));

    await run(() => button(view, `[data-catchlight-session][data-session="${first.id}"] > button`).click());
    await settle();
    expect(view.querySelector("[data-catchlight-notice]")).toBeNull();
    await run(() => button(view, `[data-catchlight-session][data-session="${opened}"] > button`).click());
    await settle();
    expect(view.querySelector("[data-catchlight-session][data-current]")?.getAttribute("data-session")).toBe(opened);
    expect(view.querySelector("[data-catchlight-notice]")).toBeNull();

    await unmount();
    editor.close();
    stop();
  });

  test("a model read from an older format says what changed as it opens, until dismissed", async () => {
    const stop = stubObservers();
    const { editor, wasm } = await fakeStack();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    const warningIcon = await mount(<Icon name="warning" />);
    await settle();

    wasm.migrated.push("Removed spine \"Hair\" (hair).", "Removed spine \"Tail\" (tail).");
    // Every timer started while it opens fires at once, so one that cleared
    // the notice would already have.
    const realTimeout = globalThis.setTimeout;
    globalThis.setTimeout = ((handler: () => void) => realTimeout(handler, 0)) as typeof setTimeout;
    try {
      await run(() => button(view, "[data-catchlight-new]").click());
      await settle();
      await run(() => new Promise((resolve) => realTimeout(resolve, 20)));
      await settle();
    } finally {
      globalThis.setTimeout = realTimeout;
    }

    expect(text(view, "[data-catchlight-notice]")).toBe(
      "Removed spine \"Hair\" (hair). (1 more in the Model tab.)",
    );
    expect(view.querySelector("[data-catchlight-toast] svg")?.outerHTML).toBe(
      warningIcon.container.innerHTML,
    );
    await run(() => button(view, "[data-catchlight-toast] button").click());
    expect(view.querySelector("[data-catchlight-notice]")).toBeNull();

    await warningIcon.unmount();
    await unmount();
    editor.close();
    stop();
  });

  test("closing the current model switches to another; closing another leaves it", async () => {
    const stop = stubObservers();
    const { editor } = await fakeStack();
    const first = await editor.newSession("akari");
    await editor.newSession("beni");
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    expect(text(view, "[data-catchlight-status]")).toContain("akari");
    const current = "[data-catchlight-session][data-current]";
    expect(view.querySelector(current)?.getAttribute("data-session")).toBe(String(first.id));

    await run(() => button(view, `${current} [data-catchlight-session-close]`).click());
    await settle();
    await settle();

    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(1);
    expect(text(view, "[data-catchlight-status]")).toContain("beni");
    expect(view.querySelector("[data-catchlight-stage][data-empty]")).toBeNull();
    expect((first.replica as FakeReplica).freed).toBe(true);

    await run(() => editor.newSession("chika"));
    await settle();
    const rows = view.querySelectorAll<HTMLElement>("[data-catchlight-session]");
    expect(rows).toHaveLength(2);
    await run(() =>
      rows[1]?.querySelector<HTMLButtonElement>("[data-catchlight-session-close]")?.click(),
    );
    await settle();
    await settle();

    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(1);
    expect(text(view, "[data-catchlight-status]")).toContain("beni");

    await unmount();
    editor.close();
    stop();
  });

  test("a deferred close uses the current model when its metadata arrives", async () => {
    const stop = stubObservers();
    const { editor } = await fakeStack();
    const first = await editor.newSession("akari");
    const second = await editor.newSession("beni");
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();
    const listSessions = editor.listSessions.bind(editor);
    const listed = await listSessions();
    let release!: (sessions: typeof listed) => void;
    const pending = new Promise<typeof listed>((resolve) => { release = resolve; });
    editor.listSessions = () => {
      editor.listSessions = listSessions;
      return pending;
    };
    const secondRow = `[data-catchlight-session][data-session="${second.id}"]`;
    const current = "[data-catchlight-session][data-current]";

    await run(() => button(view, `${secondRow} [data-catchlight-session-close]`).click());
    await run(() => button(view, `${secondRow} > button`).click());
    await settle();
    expect(view.querySelector(current)?.getAttribute("data-session")).toBe(String(second.id));

    await run(() => release(listed));
    await settle();
    await settle();
    expect(view.querySelector(current)?.getAttribute("data-session")).toBe(String(first.id));
    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(1);
    expect(view.querySelector("[data-catchlight-problem]")).toBeNull();
    expect((second.replica as FakeReplica).freed).toBe(true);
    expect((first.replica as FakeReplica).freed).toBe(false);

    await unmount();
    editor.close();
    stop();
  });

  test("closing a model never switches to a closed entry from a delayed list", async () => {
    const stop = stubObservers();
    const { editor } = await fakeStack();
    await editor.newSession("akari");
    const second = await editor.newSession("beni");
    const listSessions = editor.listSessions.bind(editor);
    const stale = await listSessions();
    let release!: (sessions: typeof stale) => void;
    const pending = new Promise<typeof stale>((resolve) => { release = resolve; });
    let hold = true;
    editor.listSessions = () => hold ? pending : listSessions();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    hold = false;
    await run(() => editor.closeSession(second.id));
    await settle();
    await run(() => release(stale));
    await settle();
    await run(() => button(view, "[data-catchlight-session][data-current] [data-catchlight-session-close]").click());
    await settle();
    await settle();

    expect(view.querySelector("[data-catchlight-problem]")?.textContent ?? null).toBeNull();
    expect(view.querySelectorAll("[data-catchlight-session]")).toHaveLength(0);
    await unmount();
    editor.close();
    stop();
  });

  test("one canvas element outlives every model: empty, open, close all, open again", async () => {
    const stop = stubObservers();
    const { editor, gpu, viewports } = await fakeStack();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    const canvas = view.querySelector("canvas");
    if (!canvas) throw new Error("no canvas in the empty state");
    expect(view.querySelector("[data-catchlight-stage][data-empty]")).not.toBeNull();
    expect(viewports).toHaveLength(0);

    await run(() => editor.newSession("akari"));
    await settle();
    expect(view.querySelector("canvas")).toBe(canvas);
    expect(view.querySelector("[data-catchlight-stage][data-empty]")).toBeNull();
    expect(viewports.filter((viewport) => viewport.freed === 0)).toHaveLength(1);

    await run(() => button(view, "[data-catchlight-session-close]").click());
    await settle();
    await settle();
    expect(view.querySelector("[data-catchlight-stage][data-empty]")).not.toBeNull();
    expect(view.querySelector("canvas")).toBe(canvas);
    expect(viewports.filter((viewport) => viewport.freed === 0)).toHaveLength(0);

    await run(() => button(view, "[data-catchlight-new]").click());
    await settle();
    expect(view.querySelector("canvas")).toBe(canvas);
    expect(viewports.filter((viewport) => viewport.freed === 0)).toHaveLength(1);
    // On the WebGL2 tier the device can only present into the canvas it was
    // acquired from, so the stage keeps one canvas across models.
    expect(gpu.acquiredFrom).toEqual([canvas]);

    await unmount();
    editor.close();
    stop();
  });

  test("a canvas that cannot be attached says so, instead of coming up blank", async () => {
    const stop = stubObservers();
    const { editor, module } = await fakeStack();
    module.failNextAcquire =
      "catchlight needs WebGPU or WebGL2 to draw and this browser offered neither";
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    await settle();

    await run(() => editor.newSession("akari"));
    await settle();
    await settle();

    expect(text(view, "[data-catchlight-problem]")).toContain("needs WebGPU or WebGL2");

    await unmount();
    editor.close();
    stop();
  });

  test("the zoom readout follows the camera, relative to the fit", async () => {
    const stop = stubObservers();
    const { editor } = await fakeStack();
    const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} manual />);
    const session = await run(() => editor.newSession("akari"));
    await settle();

    expect(text(view, "[data-catchlight-zoom]")).toBe("100%");

    (session.replica as FakeReplica).box = [10, 20, 12, 24];
    await run(() => fit(view).click());
    expect(text(view, "[data-catchlight-zoom]")).toBe("100%");

    const canvas = view.querySelector("canvas");
    if (!canvas) throw new Error("no canvas");
    await run(() =>
      canvas.dispatchEvent(
        new WheelEvent("wheel", {
          deltaY: -100,
          bubbles: true,
          cancelable: true,
        }),
      ),
    );
    expect(text(view, "[data-catchlight-zoom]")).toBe("110%");

    await run(() => button(view, "[data-catchlight-fit]").click());
    expect(text(view, "[data-catchlight-zoom]")).toBe("100%");

    await unmount();
    editor.close();
    stop();
  });
});

async function fakeEditor(): Promise<Editor> {
  return (await fakeStack()).editor;
}

async function fakeStack(options: InTabOptions = {}): Promise<{
  editor: Editor;
  wasm: FakeEditor;
  gpu: FakeGpu;
  viewports: FakeViewport[];
  module: FakeModule;
}> {
  const module = fakeWasm();
  const wasm = new module.module.CatchlightEditor() as FakeEditor;
  const editor = await Editor.create(module.module, new InTabBackend(wasm, new MemoryStorage(), {
    projects: new MemoryProjectLibrary(),
    ...options,
  }));
  return { editor, wasm, gpu: module.gpu, viewports: module.viewports, module };
}

/** happy-dom would navigate to a download otherwise. */
function stubDownload(): { names: string[]; restore(): void } {
  const names: string[] = [];
  const saved = {
    create: URL.createObjectURL,
    revoke: URL.revokeObjectURL,
    click: HTMLAnchorElement.prototype.click,
  };
  URL.createObjectURL = (): string => "blob:test";
  URL.revokeObjectURL = (): void => {};
  HTMLAnchorElement.prototype.click = function click(this: HTMLAnchorElement): void {
    if (this.hasAttribute("data-catchlight-download")) names.push(this.download);
    else saved.click.call(this);
  };
  return {
    names,
    restore: () => {
      URL.createObjectURL = saved.create;
      URL.revokeObjectURL = saved.revoke;
      HTMLAnchorElement.prototype.click = saved.click;
    },
  };
}

interface Mounted {
  container: HTMLElement;
  unmount(): Promise<void>;
}

async function mount(ui: ReactNode): Promise<Mounted> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(ui);
  });
  return {
    container,
    unmount: async () => {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    },
  };
}

async function run<T>(action: () => Promise<T> | T): Promise<T> {
  let result: T | undefined;
  await act(async () => {
    result = await action();
  });
  return result as T;
}

async function settle(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 4; i += 1) await Promise.resolve();
  });
}

function save(view: HTMLElement): HTMLButtonElement {
  return button(view, "[data-catchlight-save]");
}

function fit(view: HTMLElement): HTMLButtonElement {
  return button(view, "[data-catchlight-fit]");
}

function button(view: HTMLElement, selector: string): HTMLButtonElement {
  const found = view.querySelector<HTMLButtonElement>(selector);
  if (!found) throw new Error(`no ${selector} button`);
  return found;
}

function dockTabs(view: HTMLElement): string[] {
  return [...view.querySelectorAll("[data-catchlight-dock-header] [data-catchlight-panel-tabs] > button")].map(
    (b) => b.textContent?.trim() ?? "",
  );
}

function dockTab(view: HTMLElement, name: string): HTMLButtonElement {
  const found = [...view.querySelectorAll<HTMLButtonElement>("[data-catchlight-dock-header] [data-catchlight-panel-tabs] > button")].find(
    (b) => b.textContent?.trim() === name,
  );
  if (!found) throw new Error(`no ${name} dock tab`);
  return found;
}

function text(view: HTMLElement, selector: string): string {
  return view.querySelector(selector)?.textContent ?? "";
}

/** happy-dom lays nothing out, so a real observer would report zeroes. */
function stubObservers(): () => void {
  const saved = {
    ResizeObserver: globalThis.ResizeObserver,
    IntersectionObserver: globalThis.IntersectionObserver,
  };
  class Noop {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  }
  Object.assign(globalThis, {
    ResizeObserver: Noop,
    IntersectionObserver: Noop,
  });
  return () => Object.assign(globalThis, saved);
}
