import "../lib/test/setup.js";

import { describe, expect, test } from "bun:test";
import { Editor, InTabBackend, MemoryProjectLibrary, MemoryStorage } from "@catchlight/editor-core";
import type { ReviewAuthor, Session } from "@catchlight/editor-core";
import { fakeWasm } from "@catchlight/editor-core/fakes";
// The one loader of the built wasm in a test run: a second instance strands the first's objects.
import { loadWasm as loadEditorWasm, wasmBuilt as editorWasmBuilt } from "../../../editor-core/src/test/wasm-module.js";

import { CatchlightEditor } from "./CatchlightEditor.js";
import { mount, run, settle, stubLayout } from "../lib/test/harness.js";

const agent: ReviewAuthor = { role: "agent", id: "agent-1", name: "Agent" };

/** An in-tab editor of the built wasm, its replicas real, drawing nothing. */
async function realEditor(): Promise<{ editor: Editor; backend: InTabBackend }> {
  const real = await loadEditorWasm();
  const fake = fakeWasm({ room: real.room });
  const module = { ...fake.module, CatchlightEditor: real.CatchlightEditor, Replica: real.Replica };
  const backend = new InTabBackend(new real.CatchlightEditor() as never, new MemoryStorage(), {
    projects: new MemoryProjectLibrary(),
  });
  return { editor: await Editor.create(module as unknown as typeof fake.module, backend), backend };
}

/** The agent's round: two versions, a clip for the newest, and a question between them. */
async function agentRound(session: Session, backend: InTabBackend): Promise<{ clip: number; thread: number }> {
  await session.sendVersion({ cmd: "version_save", author: agent, label: "First" });
  await session.sendVersion({ cmd: "version_save", author: agent, label: "Second" });
  const { body: put } = await backend.sendWith({
    session: session.id,
    cmd: "review_clip_put",
    title: "Wave",
    timestep: 0.1,
    length: 21,
    lanes: [],
    author: agent,
    version: 2,
  }, []);
  if (put.result !== "review_clip_put") throw new Error(`no clip: ${put.result}`);
  const asked = await session.sendReview({
    cmd: "review_thread_add",
    target: { kind: "model" },
    author: agent,
    body: "Which hair do you like?",
    pose: [],
    images: [],
    options: [1, 2],
  });
  if (asked.result !== "review_thread") throw new Error(`no question: ${asked.result}`);
  return { clip: put.clip, thread: asked.thread.thread };
}

async function until(check: () => boolean, what: string): Promise<void> {
  for (let tries = 0; tries < 100; tries += 1) {
    if (check()) return;
    await settle();
    await run(() => new Promise((resolve) => setTimeout(resolve, 10)));
  }
  throw new Error(`timed out waiting for ${what}`);
}

function click(element: Element | null | undefined): Promise<void> {
  if (!element) throw new Error("nothing to click");
  return run(() => (element as HTMLElement).click());
}

describe("the review room", () => {
  test.skipIf(!editorWasmBuilt)(
    "plays the round's clip, comments on a moment, compares the options and picks one",
    async () => {
      const stop = stubLayout(800, 600);
      const { editor, backend } = await realEditor();
      const session = await editor.newSession("room");
      const { clip, thread } = await agentRound(session, backend);
      const { container: view, unmount } = await mount(<CatchlightEditor editor={editor} />);
      try {
        await until(() => !!view.querySelector("[data-catchlight-round-card]"), "the round card");
        expect(view.querySelector("[data-catchlight-toolbar]")).toBeNull();
        const card = view.querySelector("[data-catchlight-round-card]")!;
        expect(card.textContent).toContain("Wave");

        await click(card.querySelector("[data-catchlight-round-play]"));
        await until(() => !!view.querySelector("[data-catchlight-transport]"), "the transport");
        await click(view.querySelector('[data-catchlight-transport] [data-catchlight-play]'));
        await click(view.querySelector('[data-catchlight-step="forward"]'));
        await click(view.querySelector("[data-catchlight-comment-here]"));
        await until(() => !!view.querySelector("[data-catchlight-review-placing]"), "the composer's place");
        expect(view.querySelector("[data-catchlight-review-placing]")!.textContent).toContain("Wave");

        const box = view.querySelector<HTMLTextAreaElement>("form[data-catchlight-review-composer] textarea")!;
        await run(() => {
          const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
          set.call(box, "The wave starts late");
          box.dispatchEvent(new Event("input", { bubbles: true }));
        });
        await run(() => box.form!.requestSubmit());
        await until(
          () => session.getReview().threads.some((t) => t.comments[0]?.body === "The wave starts late"),
          "the comment on the host",
        );
        const placed = session.getReview().threads.find((t) => t.comments[0]?.body === "The wave starts late")!;
        expect(placed.comments[0]!.place?.moment?.clip).toBe(clip);
        await until(() => !!view.querySelector("[data-catchlight-marker]"), "the comment's marker");

        await click([...view.querySelectorAll("[data-catchlight-option]")].find((b) => b.textContent?.includes("v1")));
        await until(() => view.querySelectorAll("[data-catchlight-room-pane]").length === 2, "the compare");
        expect(view.querySelector("[data-catchlight-compare-bar]")).not.toBeNull();

        await click(view.querySelector("[data-catchlight-pick]"));
        await until(
          () =>
            session
              .getReview()
              .threads.find((t) => t.thread === thread)!
              .comments.some((c) => c.version === 1 || c.version === 2),
          "the pick on the host",
        );
      } finally {
        await unmount();
        editor.close();
        stop();
      }
    },
    30000,
  );
});
