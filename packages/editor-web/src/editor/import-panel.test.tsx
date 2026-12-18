import "./test/setup.js";

import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { Editor, InTabBackend, MemoryStorage } from "@catchlight/editor-core";
import { fakeWasm } from "@catchlight/editor-core/fakes";
import type { FakeEditor } from "@catchlight/editor-core/fakes";
import { EditorProvider, useLayerImport } from "../lib/index.js";
import { act, useState } from "react";
import type { Root } from "react-dom/client";
import { createRoot } from "react-dom/client";

import { ImportPanel } from "./import-panel.js";

let container: HTMLElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

function Host() {
  const layerImport = useLayerImport();
  const [open, setOpen] = useState(true);
  return (
    <>
      <button type="button" onClick={() => setOpen(!open)}>Toggle panel</button>
      {open && (
        <ImportPanel
          layerImport={layerImport}
          onImport={() => void layerImport.start()}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}

async function panel(answer: () => Response) {
  const module = fakeWasm();
  const wasm = new module.module.CatchlightEditor() as FakeEditor;
  const kept = new Map<string, string>();
  let calls = 0;
  const backend = new InTabBackend(wasm, new MemoryStorage(), {
    settings: {
      getItem: (name) => kept.get(name) ?? null,
      setItem: (name, value) => void kept.set(name, value),
      removeItem: (name) => void kept.delete(name),
    },
    fetch: () => {
      calls += 1;
      return Promise.resolve(answer());
    },
  });
  const editor = await Editor.create(module.module, backend);
  await act(async () => {
    root.render(
      <EditorProvider editor={editor}>
        <Host />
      </EditorProvider>,
    );
  });
  return { editor, wasm, calls: () => calls };
}

function named(label: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find(
    (button) => button.textContent?.trim() === label,
  );
  if (!found) throw new Error(`no ${label} button`);
  return found;
}

function labelled<T extends HTMLElement>(label: string): T {
  const found = container.querySelector<T>(`[aria-label="${label}"]`);
  if (!found) throw new Error(`nothing labelled ${label}`);
  return found;
}

async function waitForIdle(): Promise<void> {
  // Drawing and rigging each yield for a paint. Both can still be pending
  // after the last request has been sent.
  const busy = () => container.querySelector('[data-catchlight-import][aria-busy="true"]');
  for (let i = 0; i < 200 && busy(); i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
  }
  expect(busy()).toBeNull();
}

async function click(target: HTMLElement): Promise<void> {
  await act(async () => target.click());
  await waitForIdle();
}

async function beginPick(button: HTMLElement, file: File): Promise<void> {
  const input = button.nextElementSibling as HTMLInputElement;
  Object.defineProperty(input, "files", { value: [file], configurable: true });
  await act(async () => {
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

async function pick(button: HTMLElement, file: File): Promise<void> {
  await beginPick(button, file);
  await waitForIdle();
}

async function choose(label: string, value: string): Promise<void> {
  const select = labelled<HTMLSelectElement>(label);
  await act(async () => {
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

async function turnOffDrawing(): Promise<void> {
  await choose("Mouth shapes", "none");
  await choose("Closed eyes", "none");
}

async function saveKey(): Promise<void> {
  const input = container.querySelector<HTMLInputElement>('input[type="password"]')!;
  input.value = "test-key";
  await act(async () => {
    input.form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
}

const psd = () => new File([new Uint8Array([1])], "Akari.psd");

describe("importing from layers", () => {
  test("draws both pictures by default, once a key is saved", async () => {
    const { wasm, calls } = await panel(() =>
      Response.json({ data: [{ b64_json: btoa("a picture") }] }),
    );
    const request = { picture: new Uint8Array([1]), prompt: "draw", size: "1024x1024" };
    wasm.expressionArtRequests = () => ({
      mouth_sheet: request,
      closed_eyes: request,
      head_graph: request,
    });
    await pick(named("Choose PSD…"), psd());
    expect(labelled<HTMLSelectElement>("Mouth shapes").value).toBe("draw");
    expect(labelled<HTMLSelectElement>("Closed eyes").value).toBe("draw");
    expect(named("Import").disabled).toBe(true);
    expect(container.textContent).toContain("or turn drawing off");
    await saveKey();
    expect(container.textContent).toContain("Draws 2 pictures first. OpenAI charges for each.");
    expect(calls()).toBe(0);

    await click(named("Import"));
    expect(calls()).toBe(2);
    const picture = new TextEncoder().encode("a picture");
    expect(wasm.attached.at(-1)).toEqual({
      psd: new Uint8Array([1]),
      mouth_sheet: picture,
      closed_eyes: picture,
    });
  });

  test("a picture that cannot be drawn can be turned off without paying again", async () => {
    const { wasm, calls } = await panel(() =>
      Response.json({ data: [{ b64_json: btoa("a sheet") }] }),
    );
    await pick(named("Choose PSD…"), psd());
    await saveKey();
    await click(named("Import"));
    expect(container.textContent).toContain("no pair of open eyes");
    expect(wasm.requests).toEqual([]);

    await choose("Closed eyes", "none");
    await click(named("Import"));
    expect(calls()).toBe(1);
    expect(wasm.attached.at(-1)).toEqual({
      psd: new Uint8Array([1]),
      mouth_sheet: new TextEncoder().encode("a sheet"),
    });
  });

  test("rigs the chosen layers with the chosen steps and no drawing when it is off", async () => {
    const { wasm, calls } = await panel(() => Response.json({}));
    expect(named("Import").disabled).toBe(true);
    await pick(named("Choose PSD…"), psd());
    await turnOffDrawing();
    const steps = container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]');
    expect([...steps].map((step) => step.checked)).toEqual([true, true, true, true]);
    await click(steps[3]!);

    await click(named("Import"));

    const options = { blush: true, hair_shadow: true, clothing_shadows: true, tune_hair: false };
    expect(wasm.requests.filter((request) => request.cmd === "session_create")).toMatchObject([
      { name: "Akari.clm", source: { format: "see_through", options } },
    ]);
    expect(wasm.attached).toEqual([{ psd: new Uint8Array([1]) }]);
    expect(calls()).toBe(0);
  });

  test("needs a key to draw, and keeps a paid drawing when the panel closes or rigging fails", async () => {
    const { wasm, calls } = await panel(() =>
      Response.json({ data: [{ b64_json: btoa("a sheet") }] }),
    );
    await pick(named("Choose PSD…"), psd());
    await choose("Closed eyes", "none");
    expect(named("Import").disabled).toBe(true);
    expect(container.textContent).toContain("Save an OpenAI API key to draw");
    await saveKey();
    expect(container.textContent).toContain("OpenAI API key saved");
    expect(container.textContent).toContain("OpenAI charges for each");

    wasm.refuse.set("session_create", { code: "bad_request", message: "no visible face" });
    await click(named("Import"));
    expect(container.querySelector('[role="alert"]')?.textContent).toBe("no visible face");
    await click(named("Toggle panel"));
    await click(named("Toggle panel"));
    expect(named("Draw again").disabled).toBe(false);

    wasm.refuse.clear();
    await click(named("Import"));
    expect(calls()).toBe(1);
    expect(wasm.attached.at(-1)).toEqual({
      psd: new Uint8Array([1]),
      mouth_sheet: new TextEncoder().encode("a sheet"),
    });
  });

  test("rigs nothing when a drawing fails, and forgets drawings of other layers", async () => {
    let status = 400;
    const { wasm, calls } = await panel(() =>
      status === 200
        ? Response.json({ data: [{ b64_json: btoa("a sheet") }] })
        : Response.json({ error: { message: "no drawing" } }, { status }),
    );
    await pick(named("Choose PSD…"), psd());
    await choose("Closed eyes", "none");
    await saveKey();
    await click(named("Import"));
    expect(container.textContent).toContain("no drawing (status 400)");
    expect(wasm.requests).toEqual([]);

    status = 200;
    await click(named("Draw now"));
    expect(calls()).toBe(2);
    await pick(named("Choose another PSD…"), psd());
    expect(named("Draw now").disabled).toBe(false);
  });

  test("a picked picture is sent as it is", async () => {
    const { wasm, calls } = await panel(() => Response.json({}));
    await pick(named("Choose PSD…"), psd());
    await choose("Mouth shapes", "none");
    await choose("Closed eyes", "file");
    await click(named("Import"));
    expect(container.textContent).toContain("picture is missing");
    await pick(labelled("Choose the closed eyes image"), new File([new Uint8Array([7])], "e.png"));
    await pick(labelled("Choose the original drawing"), new File([new Uint8Array([8])], "d.png"));
    await click(named("Import"));
    expect(wasm.attached.at(-1)).toEqual({
      psd: new Uint8Array([1]),
      drawing: new Uint8Array([8]),
      closed_eyes: new Uint8Array([7]),
    });
    expect(calls()).toBe(0);
  });

  test("other layers do not keep the pictures of the last ones", async () => {
    const { editor, wasm } = await panel(() => Response.json({}));
    const readLayers = editor.readLayers.bind(editor);
    let mouthSheet: Uint8Array | undefined = new Uint8Array([9]);
    editor.readLayers = async (files) => ({
      ...(await readLayers(files)),
      ...(mouthSheet && { mouthSheet }),
    });
    await pick(named("Choose PSD…"), psd());
    expect(labelled<HTMLSelectElement>("Mouth shapes").value).toBe("file");
    mouthSheet = undefined;
    await pick(named("Choose another PSD…"), psd());
    expect(labelled<HTMLSelectElement>("Mouth shapes").value).toBe("draw");
    await turnOffDrawing();
    await click(named("Import"));
    expect(wasm.attached.at(-1)).toEqual({ psd: new Uint8Array([1]) });
  });

  test("pictures beside other layers do not undo turning drawing off", async () => {
    const { editor, wasm, calls } = await panel(() => Response.json({}));
    await saveKey();
    await turnOffDrawing();
    const readLayers = editor.readLayers.bind(editor);
    let mouthSheet: Uint8Array | undefined = new Uint8Array([9]);
    editor.readLayers = async (files) => ({
      ...(await readLayers(files)),
      ...(mouthSheet && { mouthSheet }),
    });
    await pick(named("Choose PSD…"), psd());
    expect(labelled<HTMLSelectElement>("Mouth shapes").value).toBe("file");
    mouthSheet = undefined;
    await pick(named("Choose another PSD…"), psd());
    expect(labelled<HTMLSelectElement>("Mouth shapes").value).toBe("none");
    await click(named("Import"));
    expect(wasm.attached.at(-1)).toEqual({ psd: new Uint8Array([1]) });
    expect(calls()).toBe(0);
  });

  test("a picture chosen before the first layers is kept", async () => {
    const { wasm } = await panel(() => Response.json({}));
    await choose("Mouth shapes", "none");
    await choose("Closed eyes", "file");
    await pick(labelled("Choose the closed eyes image"), new File([new Uint8Array([7])], "e.png"));
    await pick(named("Choose PSD…"), psd());
    await click(named("Import"));
    expect(wasm.attached.at(-1)).toEqual({
      psd: new Uint8Array([1]),
      closed_eyes: new Uint8Array([7]),
    });
  });

  test("nothing is drawn while other layers are read", async () => {
    const { editor, calls } = await panel(() => Response.json({}));
    await pick(named("Choose PSD…"), psd());
    await choose("Closed eyes", "none");
    await saveKey();
    expect(named("Draw now").disabled).toBe(false);
    const readLayers = editor.readLayers.bind(editor);
    let finish = () => {};
    const held = new Promise<void>((resolve) => (finish = resolve));
    editor.readLayers = async (files) => {
      await held;
      return readLayers(files);
    };
    await beginPick(named("Choose another PSD…"), psd());
    expect(named("Draw now").disabled).toBe(true);
    expect(named("Reading…").disabled).toBe(true);
    await act(async () => finish());
    await waitForIdle();
    expect(named("Draw now").disabled).toBe(false);
    expect(calls()).toBe(0);
  });
});
