import "./test/setup.js";

import { describe, expect, test } from "bun:test";

import { EditorProvider, ModelHealth } from "./index.js";
import { harness, mount } from "./test/harness.js";

/** What the editor answers for a format-5 file with 100 spines: one line per kind of change. */
const HUNDRED_SPINES = [
  'Removed 100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more: this version of Catchlight has no spine nodes.',
  'The art beneath 100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more, no longer bends. The 100 nodes directly beneath them moved up, each to its nearest ancestor that remains.',
  'Dropped 100 bindings on 100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more; their params stay in the model.',
  '"Bead 0" (bead-0), "Bead 1" (bead-1), "Bead 2" (bead-2) and 97 more could not keep their exact placement, because a removed spine\'s rotation and uneven scale combine into a skew; they were placed as close as possible.',
  '100 spines, "Strand 0" (spine-0), "Strand 1" (spine-1), "Strand 2" (spine-2) and 97 more, were disabled, so their children are now disabled.',
];

describe("model health", () => {
  test("what opening an older file changed is listed ahead of the model's own warnings", async () => {
    const { editor, wasm } = await harness();
    wasm.migrated.push("Removed spine \"Hair\" (hair).", "Removed spine \"Tail\" (tail).");
    const session = await editor.openFile(new TextEncoder().encode("a model"), "old.clm");

    const { container, unmount } = await mount(
      <EditorProvider editor={editor}>
        <ModelHealth session={session} />
      </EditorProvider>,
    );

    expect(container.querySelector("[data-catchlight-health]")).toBeNull();
    expect(container.querySelector("[data-catchlight-hint]")?.textContent).toBe("2 things to check");
    expect([...container.querySelectorAll("[data-catchlight-warning]")].map((w) => w.textContent)).toEqual([
      "Removed spine \"Hair\" (hair).",
      "Removed spine \"Tail\" (tail).",
    ]);
    await unmount();
  });

  test("a hundred spines list as one row per kind of change", async () => {
    const { editor, wasm } = await harness();
    wasm.migrated.push(...HUNDRED_SPINES);
    const session = await editor.openFile(new TextEncoder().encode("a model"), "old.clm");

    const { container, unmount } = await mount(
      <EditorProvider editor={editor}>
        <ModelHealth session={session} />
      </EditorProvider>,
    );

    expect(container.querySelector("[data-catchlight-hint]")?.textContent).toBe("5 things to check");
    expect([...container.querySelectorAll("[data-catchlight-warning]")].map((w) => w.textContent)).toEqual(HUNDRED_SPINES);
    await unmount();
  });

  test("a session attached from the list, opened elsewhere, lists its warnings", async () => {
    const { editor, wasm } = await harness();
    wasm.migrated.push(...HUNDRED_SPINES);
    wasm.handle(JSON.stringify({ id: 900, cmd: "session_create", name: "launched" }));
    const [info] = await editor.listSessions();
    const session = await editor.attachSession(info!);

    const { container, unmount } = await mount(
      <EditorProvider editor={editor}>
        <ModelHealth session={session} />
      </EditorProvider>,
    );

    expect([...container.querySelectorAll("[data-catchlight-warning]")].map((w) => w.textContent)).toEqual(HUNDRED_SPINES);
    await unmount();
  });

  test("a model with nothing to say is ready", async () => {
    const { editor } = await harness();
    const session = await editor.newSession();
    const { container, unmount } = await mount(
      <EditorProvider editor={editor}>
        <ModelHealth session={session} />
      </EditorProvider>,
    );
    expect(container.querySelector("[data-catchlight-health]")?.textContent).toContain("Ready to create");
    await unmount();
  });
});
