/** Boots the editor demo in-tab or connected to a server. */

import {
  ConnectedBackend,
  Editor,
  InTabBackend,
  MemoryStorage,
  OpfsStorage,
} from "@catchlight/editor-core";
import type { Backend, Session, Storage } from "@catchlight/editor-core";
import { CatchlightEditor, fitCamera } from "@catchlight/editor-web";
import "@catchlight/editor-web/theme.css";
// wasm-bindgen's bundler target initializes itself on import.
import * as catchlight from "@catchlight/wasm";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { lan, loadExample, type Example } from "./examples.js";
import { report, showLoading } from "./loading.js";

declare const __CATCHLIGHT_EXAMPLE__: Example | null;
const example = __CATCHLIGHT_EXAMPLE__ ?? lan;

export async function start(): Promise<void> {
  const server = new URLSearchParams(location.search).get("server");
  showLoading("Starting editor…", "Preparing your workspace");
  const editor = await Editor.create(catchlight, await pick(server));
  if (server === null) await openStarter(editor, example).catch(report);
  mount(editor);
  probe(editor);
}

async function pick(server: string | null): Promise<Backend> {
  if (server !== null) return ConnectedBackend.connect(server);
  return new InTabBackend(new catchlight.CatchlightEditor(), await store(), {
    keepEdited: true,
    // SQLite, fetched only when a .clp file is brought in or taken away.
    clp: () => import("@catchlight/wasm/clp.js"),
  });
}

/** Private windows lack OPFS; fall back rather than refuse to start. */
async function store(): Promise<Storage> {
  if (!OpfsStorage.available()) return new MemoryStorage();
  try {
    return await OpfsStorage.open();
  } catch (cause) {
    report(cause);
    return new MemoryStorage();
  }
}

/** Reported rather than thrown: a failed starter should not withhold a working editor. */
async function openStarter(editor: Editor, example: Example): Promise<Session> {
  const bytes = await loadExample(example);
  return editor.openFile(bytes, example.name);
}

function mount(editor: Editor): void {
  const host = document.getElementById("editor");
  if (!host) throw new Error("index.html has no #editor to mount into");
  createRoot(host).render(
    <StrictMode>
      <div className="demo-shell">
        <nav className="demo-nav"><a href={import.meta.env.BASE_URL}>← Catchlight</a><span>Editor demo</span></nav>
        <CatchlightEditor
          editor={editor}
          onOpenStarter={() => openStarter(editor, example)}
          agentConnect={() => (
            <p>
              This demo keeps the model in this tab. Open it with <code>catchlight-editor</code> to share the
              session with an agent.
            </p>
          )}
        />
      </div>
    </StrictMode>,
  );
}

/** `?probe=1` exposes the editor and `fitCamera` to the browser smoke test (`e2e/drive.ts`). */
function probe(editor: Editor): void {
  if (!new URLSearchParams(globalThis.location.search).has("probe")) return;
  (globalThis as unknown as Record<string, unknown>).__catchlightProbe = {
    editor,
    fitCamera,
  };
}
