import "./test/setup.js";

import { describe, expect, test } from "bun:test";

import { EditorProvider, ModelHealth } from "./index.js";
import { harness, mount } from "./test/harness.js";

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
