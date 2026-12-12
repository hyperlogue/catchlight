import "./test/setup.js";

import { describe, expect, test } from "bun:test";
import { Editor } from "@catchlight/editor-core";
import { fakeWasm, readStructure, ScriptedBackend } from "@catchlight/editor-core/fakes";

import { EditorProvider, FileSave, keptInProject, saveKey, saveState, useFileSave } from "./index.js";
import type { FileSaver, SaveOutcome } from "./index.js";
import { fire, harness, mount, settle } from "./test/harness.js";

describe("exporting as", () => {
  test("sends the key typed and downloads the bytes the store holds", async () => {
    const { editor, wasm } = await harness();
    const session = await editor.newSession("akari");
    const download = stubDownload();
    const outcomes: SaveOutcome[] = [];

    const view = await mount(
      <EditorProvider editor={editor}>
        <FileSave.Root session={session} onSaved={(outcome) => outcomes.push(outcome)} />
      </EditorProvider>,
    );
    const input = view.container.querySelector<HTMLInputElement>("[data-catchlight-save-as]");
    const form = view.container.querySelector("form");
    if (!input || !form) throw new Error("no save-as form");

    input.value = "copy";
    await fire(form, new Event("submit", { bubbles: true, cancelable: true }));
    await settle();
    await settle();

    expect(wasm.requests.find((request) => request.cmd === "clm_export")).toMatchObject({
      path: "copy.clm",
    });
    expect(outcomes).toEqual([{ key: "copy.clm", downloaded: true }]);

    expect(download.names).toEqual(["copy.clm"]);
    const blob = download.blobs[0];
    if (!blob) throw new Error("nothing was downloaded");
    expect(readStructure(new Uint8Array(await blob.arrayBuffer())).title).toBe("akari");

    await view.unmount();
    download.restore();
  });

  test("a save this tab cannot read back is reported, not downloaded", async () => {
    const backend = new ScriptedBackend();
    backend.replies.set("session_create", { body: { result: "session", session: 1 }, rev: 1 });
    backend.replies.set("clm_export", { body: { result: "saved", path: "out/akari.clm" }, rev: 1 });
    const editor = await Editor.create(fakeWasm().module, backend);
    const session = await editor.newSession();
    const download = stubDownload();
    let api: FileSaver | undefined;

    function Host() {
      api = useFileSave(session);
      return null;
    }
    const view = await mount(
      <EditorProvider editor={editor}>
        <Host />
      </EditorProvider>,
    );

    expect(await api?.save("akari")).toEqual({ key: "out/akari.clm", downloaded: false });
    expect(download.names).toEqual([]);

    await view.unmount();
    download.restore();
  });

  test("the line beside the save button says how the session is kept", () => {
    const of = (info: Partial<Parameters<typeof saveState>[0]>) =>
      saveState({ file: null, dirty: false, ...info });
    expect(of({})).toEqual({ text: "No changes", attention: false });
    expect(of({ dirty: true })).toEqual({ text: "Not saved yet", attention: true });
    expect(of({ file: "a.clp" })).toEqual({ text: "All changes saved", attention: false });
    expect(of({ file: "a.clp", dirty: true })).toEqual({ text: "Saving…", attention: false });
    expect(of({ file: "a.clp", dirty: true, save_problem: "the disk is full" })).toEqual({
      text: "Not saved: the disk is full",
      attention: true,
    });
    expect(of({ file: "a.clm", read_only: { why: "model" } }).text).toBe("Read-only · .clm model");
    expect(of({ file: "a.clp", read_only: { why: "open_elsewhere", holder: "" } }).text).toBe(
      "Read-only · open elsewhere",
    );
    expect(keptInProject({ file: "a.clm" })).toBe(false);
    expect(keptInProject({ file: "a.CLP" })).toBe(true);
  });

  test("a project's name exports as a model's", () => {
    expect(saveKey("akari.clp")).toBe("akari.clm");
  });

  test("the key is the name flattened, sanitized, and ending in .clm", () => {
    expect(saveKey("copy")).toBe("copy.clm");
    expect(saveKey("models/Akari Final.CLM")).toBe("Akari_Final.CLM");
    expect(saveKey("rig.inx")).toBe("rig.inx.clm");
    expect(saveKey("")).toBe("untitled.clm");
  });
});

// Stubs the download anchor; happy-dom would otherwise navigate to the blob URL.
function stubDownload(): { blobs: Blob[]; names: string[]; restore(): void } {
  const blobs: Blob[] = [];
  const names: string[] = [];
  const saved = {
    create: URL.createObjectURL,
    revoke: URL.revokeObjectURL,
    click: HTMLAnchorElement.prototype.click,
  };
  URL.createObjectURL = (blob: Blob | MediaSource): string => {
    blobs.push(blob as Blob);
    return `blob:test/${blobs.length}`;
  };
  URL.revokeObjectURL = (): void => {};
  HTMLAnchorElement.prototype.click = function click(this: HTMLAnchorElement): void {
    if (this.hasAttribute("data-catchlight-download")) names.push(this.download);
  };
  return {
    blobs,
    names,
    restore: () => {
      URL.createObjectURL = saved.create;
      URL.revokeObjectURL = saved.revoke;
      HTMLAnchorElement.prototype.click = saved.click;
    },
  };
}
