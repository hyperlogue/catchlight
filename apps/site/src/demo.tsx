/** Boots the editor demo in-tab or connected to a server. */

import {
  ConnectedBackend,
  Editor,
  InTabBackend,
  MemoryProjectLibrary,
  MemoryStorage,
} from "@catchlight/editor-core";
import type { Backend, Session } from "@catchlight/editor-core";
import { CatchlightEditor, fitCamera } from "@catchlight/editor-web";
import "@catchlight/editor-web/theme.css";
// wasm-bindgen's bundler target initializes itself on import.
import * as catchlight from "@catchlight/wasm";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { lan, loadExample, type Example } from "./examples.js";
import { report, showLoading } from "./loading.js";
import { Replay, ReplayBar, useReplay } from "./replay-bar.js";
import type { Recording } from "./replay.js";
import "./replay.css";

declare const __CATCHLIGHT_EXAMPLE__: Example | null;
const example = __CATCHLIGHT_EXAMPLE__ ?? lan;

export async function start(): Promise<void> {
  const query = new URLSearchParams(location.search);
  const server = query.get("server");
  // In the tab, the room replays a recorded session unless Manual mode is asked for.
  const replaying = server === null && !query.has("manual") && __CATCHLIGHT_EXAMPLE__ === null;
  showLoading("Starting editor…", "Preparing your workspace");
  const editor = await Editor.create(catchlight, await pick(server, replaying));
  if (replaying) {
    const [bytes, recording] = await Promise.all([
      loadExample(example),
      import("./replay/session.json").then((module) => module.default as Recording),
    ]);
    const replay = new Replay(recording, editor, () => editor.openFile(bytes, example.name));
    await replay.begin().catch(report);
    mountReplay(editor, replay);
    probe(editor, replay);
    if (!matchMedia("(prefers-reduced-motion: reduce)").matches && !query.has("probe")) replay.play();
    return;
  }
  if (server === null) await openStarter(editor, example).catch(report);
  mount(editor);
  probe(editor);
}

async function pick(server: string | null, replaying: boolean): Promise<Backend> {
  if (server !== null) return ConnectedBackend.connect(server);
  return new InTabBackend(new catchlight.CatchlightEditor(), new MemoryStorage(), {
    // A replay keeps nothing once the tab closes: what the visitor does stays in it.
    ...(replaying ? { projects: new MemoryProjectLibrary() } : {}),
    // SQLite, fetched only when a .clp file is brought in or taken away.
    clp: () => import("@catchlight/wasm/clp.js"),
  });
}

/** Reported rather than thrown: a failed starter should not withhold a working editor. */
async function openStarter(editor: Editor, example: Example): Promise<Session> {
  const bytes = await loadExample(example);
  return editor.openFile(bytes, example.name);
}

function host(): HTMLElement {
  const element = document.getElementById("editor");
  if (!element) throw new Error("index.html has no #editor to mount into");
  return element;
}

const Nav = () => (
  <nav className="demo-nav"><a href={import.meta.env.BASE_URL}>← Catchlight</a><span>Editor demo</span></nav>
);

const NO_AGENT = () => (
  <p>
    This demo keeps the model in this tab. Open it with <code>catchlight-editor</code> to share the
    session with an agent.
  </p>
);

function mount(editor: Editor): void {
  createRoot(host()).render(
    <StrictMode>
      <div className="demo-shell">
        <Nav />
        <CatchlightEditor
          editor={editor}
          manual={new URLSearchParams(location.search).has("manual")}
          onOpenStarter={() => openStarter(editor, example)}
          agentConnect={NO_AGENT}
        />
      </div>
    </StrictMode>,
  );
}

function Replayed({ editor, replay }: { editor: Editor; replay: Replay }) {
  const { generation } = useReplay(replay);
  return (
    <div className="demo-shell">
      <Nav />
      <CatchlightEditor
        key={generation}
        editor={editor}
        agentConnect={NO_AGENT}
        onOpenStarter={() => openStarter(editor, example)}
        banner={<ReplayBar replay={replay} />}
      />
    </div>
  );
}

function mountReplay(editor: Editor, replay: Replay): void {
  createRoot(host()).render(
    <StrictMode>
      <Replayed editor={editor} replay={replay} />
    </StrictMode>,
  );
}

/**
 * `?probe=1` exposes the editor and `fitCamera` to the browser smoke test
 * (`e2e/drive.ts`), and the replay when one runs (`e2e/replay.ts`).
 */
function probe(editor: Editor, replay?: Replay): void {
  if (!new URLSearchParams(globalThis.location.search).has("probe")) return;
  (globalThis as unknown as Record<string, unknown>).__catchlightProbe = {
    editor,
    fitCamera,
    replay,
  };
}
