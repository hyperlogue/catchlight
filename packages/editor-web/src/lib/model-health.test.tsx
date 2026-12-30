import "./test/setup.js";

import { describe, expect, test } from "bun:test";

import { EditorProvider, ModelHealth } from "./index.js";
import { harness, mount } from "./test/harness.js";

/** What opening an older file can answer: one line per kind of change. */
const CHANGES = [
  'Moved 100 nodes, "Strand 0" (strand-0), "Strand 1" (strand-1), "Strand 2" (strand-2) and 97 more, each up to its nearest ancestor that remains.',
  'Dropped 100 bindings on 100 nodes, "Strand 0" (strand-0), "Strand 1" (strand-1), "Strand 2" (strand-2) and 97 more; their params stay in the model.',
  '"Bead 0" (bead-0), "Bead 1" (bead-1), "Bead 2" (bead-2) and 97 more could not keep their exact placement; they were placed as close as possible.',
];

describe("model health", () => {
  test("what opening an older file changed is listed ahead of the model's own warnings", async () => {
    const { editor, wasm } = await harness();
    wasm.migrated.push("Moved \"Hair\" (hair).", "Moved \"Tail\" (tail).");
    const session = await editor.openFile(new TextEncoder().encode("a model"), "old.clm");

    const { container, unmount } = await mount(
      <EditorProvider editor={editor}>
        <ModelHealth session={session} />
      </EditorProvider>,
    );

    expect(container.querySelector("[data-catchlight-health]")).toBeNull();
    expect(container.querySelector("[data-catchlight-hint]")?.textContent).toBe("2 warnings");
    expect([...container.querySelectorAll("[data-catchlight-warning]")].map((w) => w.textContent)).toEqual([
      "Moved \"Hair\" (hair).",
      "Moved \"Tail\" (tail).",
    ]);
    await unmount();
  });

  test("many changes list as one row per kind", async () => {
    const { editor, wasm } = await harness();
    wasm.migrated.push(...CHANGES);
    const session = await editor.openFile(new TextEncoder().encode("a model"), "old.clm");

    const { container, unmount } = await mount(
      <EditorProvider editor={editor}>
        <ModelHealth session={session} />
      </EditorProvider>,
    );

    expect(container.querySelector("[data-catchlight-hint]")?.textContent).toBe("3 warnings");
    expect([...container.querySelectorAll("[data-catchlight-warning]")].map((w) => w.textContent)).toEqual(CHANGES);
    await unmount();
  });

  test("a session attached from the list, opened elsewhere, lists its warnings", async () => {
    const { editor, wasm } = await harness();
    wasm.migrated.push(...CHANGES);
    wasm.handle(JSON.stringify({ id: 900, cmd: "session_create", name: "launched" }));
    const [info] = await editor.listSessions();
    const session = await editor.attachSession(info!);

    const { container, unmount } = await mount(
      <EditorProvider editor={editor}>
        <ModelHealth session={session} />
      </EditorProvider>,
    );

    expect([...container.querySelectorAll("[data-catchlight-warning]")].map((w) => w.textContent)).toEqual(CHANGES);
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
    expect(container.querySelector("[data-catchlight-health]")?.textContent).toContain("Validation passed");
    await unmount();
  });
});
