import "./test/setup.js";

import { expect, test } from "bun:test";
import { MemoryProjectLibrary } from "@catchlight/editor-core";
import type { Session } from "@catchlight/editor-core";

import { EditorProvider, ProjectList } from "./index.js";
import { fire, harness, mount, run, settle } from "./test/harness.js";

test("the tab's projects are listed, opened, renamed and deleted", async () => {
  const { editor } = await harness({
    projects: new MemoryProjectLibrary(),
    saveAfter: { quietMs: 0, longestMs: 0 },
    keepEdited: true,
  });
  const opened: Session[] = [];
  const errors: unknown[] = [];
  const view = await mount(
    <EditorProvider editor={editor}>
      <ProjectList.Root onOpened={(session) => opened.push(session)} onError={(cause) => errors.push(cause)} />
    </EditorProvider>,
  );
  const rows = () => [...view.container.querySelectorAll<HTMLElement>("[data-catchlight-project]")];
  const button = (row: HTMLElement, label: string) => {
    const found = [...row.querySelectorAll("button")].find(
      (each) => (each.getAttribute("aria-label") ?? each.textContent ?? "").startsWith(label),
    );
    if (!found) throw new Error(`no ${label} button`);
    return found;
  };
  const click = async (target: HTMLElement) => {
    await fire(target, new MouseEvent("click", { bubbles: true }));
    for (let turn = 0; turn < 6; turn += 1) await settle();
  };

  const session = await run(() => editor.newSession("akari"));
  await settle();
  expect(rows()).toHaveLength(0);

  await run(() => session.send({ cmd: "node_add", parent: "root", kind: "part", name: "hair" }));
  for (let turn = 0; turn < 6; turn += 1) await settle();
  expect(rows().map((row) => row.querySelector("[data-catchlight-project-open]")?.textContent)).toEqual(["akari"]);
  expect(rows()[0]?.hasAttribute("data-open")).toBe(true);
  expect(button(rows()[0]!, "Rename").disabled).toBe(true);
  expect(button(rows()[0]!, "Delete").disabled).toBe(true);

  await run(() => editor.closeSession(session.id));
  for (let turn = 0; turn < 6; turn += 1) await settle();
  expect(rows()[0]?.hasAttribute("data-open")).toBe(false);

  await click(button(rows()[0]!, "Rename"));
  const input = view.container.querySelector<HTMLInputElement>("[data-catchlight-project-rename] input");
  const form = view.container.querySelector("[data-catchlight-project-rename]");
  if (!input || !form) throw new Error("no rename form");
  input.value = "hana";
  await fire(form, new Event("submit", { bubbles: true, cancelable: true }));
  for (let turn = 0; turn < 6; turn += 1) await settle();
  expect(await editor.listProjects()).toEqual(["hana.clp"]);
  expect(rows().map((row) => row.querySelector("[data-catchlight-project-open]")?.textContent)).toEqual(["hana"]);

  await click(button(rows()[0]!, "hana"));
  expect(opened).toHaveLength(1);
  expect((await editor.listSessions())[0]).toMatchObject({ file: "hana.clp", dirty: false });
  await run(() => editor.closeSession(opened[0]!.id));
  for (let turn = 0; turn < 6; turn += 1) await settle();

  await click(button(rows()[0]!, "Delete"));
  expect(await editor.listProjects()).toEqual(["hana.clp"]);
  const confirm = view.container.querySelector<HTMLElement>("[data-catchlight-project-delete]");
  if (!confirm) throw new Error("no delete confirmation");
  await click(confirm);
  expect(await editor.listProjects()).toEqual([]);
  expect(rows()).toHaveLength(0);
  expect(errors).toEqual([]);

  await view.unmount();
});
