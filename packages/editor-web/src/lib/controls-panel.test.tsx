import "./test/setup.js";

import { describe, expect, test } from "bun:test";
import type { Session } from "@catchlight/editor-core";
import type { FakeDoc } from "@catchlight/editor-core/fakes";

import { ControlsPanel, EditorProvider, groupControls } from "./index.js";
import { enter, fakeReplica, fire, harness, mount, run } from "./test/harness.js";

async function seeded(setup?: (doc: FakeDoc) => void, selection?: { selected?: string; onSelectNode?: (node: string) => void }) {
  const { editor, wasm } = await harness();
  const session = await editor.newSession();
  const errors: unknown[] = [];
  await run(() => session.send({ cmd: "param_add", name: "Jaw", min: 0, max: 1, default: 0 }));
  await run(() => session.send({ cmd: "param_add", name: "Turn", min: -30, max: 30, default: 0 }));
  if (setup) {
    setup(wasm.docs.get(session.id)!);
    // Any edit feeds the replica what the test put on the doc.
    await run(() => session.send({ cmd: "param_add", name: "Spare", min: 0, max: 1, default: 0 }));
  }
  const view = await mount(
    <EditorProvider editor={editor}>
      <ControlsPanel session={session} onError={(e) => errors.push(e)} {...selection} />
    </EditorProvider>,
  );
  return { session, wasm, view, errors };
}

function card(container: HTMLElement, control: string): HTMLElement {
  const found = container.querySelector<HTMLElement>(`[data-catchlight-control-card][data-control="${control}"]`);
  if (!found) throw new Error(`no card for ${control}`);
  return found;
}

function paramId(session: Session, name: string): string {
  return session.params().find((p) => p.name === name)!.id;
}

async function choose(select: HTMLSelectElement, value: string): Promise<void> {
  select.value = value;
  await fire(select, new Event("change", { bubbles: true }));
}

async function slide(input: HTMLInputElement, value: number): Promise<void> {
  input.value = String(value);
  await fire(input, new Event("input", { bubbles: true }));
}

describe("grouping the controls", () => {
  test("puts each standard control under its heading and an unknown mapped one under Other", () => {
    const groups = groupControls(
      [
        { name: "mouth_open", one_sided: true },
        { name: "head_yaw", one_sided: false },
        { name: "blush", one_sided: true },
        { name: "leg_left_swing", one_sided: false },
      ],
      [{ control: "tail_wag", param: "p", stops: [0, 0, 1], control_range: [-1, 1] }],
    );
    expect(groups.map((g) => [g.title, g.entries.map((e) => e.name)])).toEqual([
      ["Head", ["head_yaw"]],
      ["Body", ["leg_left_swing"]],
      ["Cheeks", ["blush"]],
      ["Mouth", ["mouth_open"]],
      ["Other", ["tail_wag"]],
    ]);
    expect(groups.at(-1)!.entries[0]!.standard).toBe(false);
  });
});

describe("the controls panel", () => {
  test("shows every standard control unmapped on a model without mappings", async () => {
    const { view } = await seeded();
    const headings = [...view.container.querySelectorAll("[data-catchlight-control-group] > h3")].map((h) => h.textContent);
    expect(headings).toEqual(["Head", "Mouth"]);
    expect(view.container.querySelectorAll("[data-catchlight-control-card]")).toHaveLength(3);
    expect(view.container.querySelector("[data-catchlight-control-count]")?.textContent).toBe("0 of 3 mapped");
    const slider = card(view.container, "head_yaw").querySelector<HTMLInputElement>("[data-catchlight-control-slider]")!;
    expect(slider.disabled).toBe(true);
    expect(slider.min).toBe("-1");
    expect(card(view.container, "mouth_open").querySelector<HTMLInputElement>("input[type=range]")!.min).toBe("0");
    expect(card(view.container, "head_yaw").querySelector("[data-catchlight-control-stops]")).toBeNull();
    await view.unmount();
  });

  test("picking a param maps with the server's stops, and Unmapped unmaps", async () => {
    const { session, wasm, view } = await seeded();
    const jaw = paramId(session, "Jaw");
    await choose(card(view.container, "mouth_open").querySelector("select")!, jaw);
    expect(wasm.requests.at(-1)).toEqual({
      id: expect.any(Number),
      session: session.id,
      cmd: "humanoid_map",
      control: "mouth_open",
      param: jaw,
      nonstandard: false,
    });
    const mapped = card(view.container, "mouth_open");
    expect(mapped.hasAttribute("data-mapped")).toBe(true);
    expect(mapped.querySelector<HTMLInputElement>("[data-catchlight-control-slider]")!.disabled).toBe(false);
    expect([...mapped.querySelectorAll<HTMLInputElement>("[data-catchlight-control-stops] input")].map((i) => i.value)).toEqual(["0", "0", "1"]);
    expect(view.container.querySelector("[data-catchlight-control-count]")?.textContent).toBe("1 of 3 mapped");

    await choose(mapped.querySelector("select")!, "");
    expect(wasm.requests.at(-1)).toMatchObject({ cmd: "humanoid_unmap", control: "mouth_open" });
    expect(card(view.container, "mouth_open").hasAttribute("data-mapped")).toBe(false);
    await view.unmount();
  });

  test("editing a stop re-maps with all three stops", async () => {
    const { session, wasm, view } = await seeded((doc) => {
      doc.humanoid = [{ control: "head_yaw", param: doc.params.find((p) => p.name === "Turn")!.id, stops: [-30, 0, 30], control_range: [-1, 1] }];
    });
    const plus = card(view.container, "head_yaw").querySelector<HTMLInputElement>("[aria-label='head_yaw stop at +1']")!;
    await enter(plus, "20");
    expect(wasm.requests.at(-1)).toMatchObject({
      cmd: "humanoid_map",
      control: "head_yaw",
      param: paramId(session, "Turn"),
      stops: [-30, 0, 20],
      nonstandard: false,
    });
    await view.unmount();
  });

  test("the slider gives a control a live value, and clearing it removes the value instead of setting 0", async () => {
    const { session, view } = await seeded((doc) => {
      doc.humanoid = [{ control: "head_yaw", param: doc.params[1]!.id, stops: [-30, 0, 30], control_range: [-1, 1] }];
    });
    const yaw = card(view.container, "head_yaw");
    const clear = yaw.querySelector<HTMLButtonElement>("[aria-label='Clear head_yaw live value']")!;
    expect(clear.disabled).toBe(true);
    await slide(yaw.querySelector<HTMLInputElement>("[data-catchlight-control-slider]")!, 0.5);
    expect(fakeReplica(session).live.controls).toEqual({ head_yaw: 0.5 });
    expect(yaw.hasAttribute("data-live")).toBe(true);
    expect(yaw.querySelector("output")?.textContent).toBe("0.50");

    await run(() => clear.click());
    expect(fakeReplica(session).live.controls).toEqual({});
    expect(yaw.hasAttribute("data-live")).toBe(false);
    expect(yaw.querySelector("output")?.textContent).toBe("–");
    await view.unmount();
  });

  test("moving the mapped param's slider clears the control's live value", async () => {
    const { session, view } = await seeded((doc) => {
      doc.humanoid = [{ control: "head_yaw", param: doc.params[1]!.id, stops: [-30, 0, 30], control_range: [-1, 1] }];
    });
    await slide(card(view.container, "head_yaw").querySelector<HTMLInputElement>("[data-catchlight-control-slider]")!, -1);
    await run(() => session.setParam(paramId(session, "Turn"), 4));
    expect(card(view.container, "head_yaw").hasAttribute("data-live")).toBe(false);
    await view.unmount();
  });

  test("Mapped only hides what is still to map", async () => {
    const { view } = await seeded((doc) => {
      doc.humanoid = [{ control: "head_yaw", param: doc.params[1]!.id, stops: [-30, 0, 30], control_range: [-1, 1] }];
    });
    const toggle = view.container.querySelector<HTMLInputElement>("[data-catchlight-toggle] input")!;
    expect(toggle.checked).toBe(false);
    await run(() => toggle.click());
    expect([...view.container.querySelectorAll("[data-catchlight-control-card]")].map((c) => c.getAttribute("data-control"))).toEqual(["head_yaw"]);
    await view.unmount();
  });

  test("a control outside the standard is listed under Other and asks before re-mapping", async () => {
    const { session, wasm, view } = await seeded((doc) => {
      doc.humanoid = [{ control: "tail_wag", param: doc.params[0]!.id, stops: [0, 0, 1], control_range: [-1, 1] }];
    });
    const other = view.container.querySelector("[data-catchlight-control-group][aria-label='Other']")!;
    expect(other.querySelector("[data-control='tail_wag']")?.hasAttribute("data-nonstandard")).toBe(true);

    await enter(card(view.container, "tail_wag").querySelector<HTMLInputElement>("[aria-label='tail_wag stop at +1']")!, "0.5");
    expect(wasm.requests.at(-1)).toMatchObject({ cmd: "humanoid_map", nonstandard: false });
    const dialog = view.container.querySelector("dialog")!;
    expect(dialog.textContent).toContain("is not a standard humanoid control");

    await run(() => [...dialog.querySelectorAll("button")].find((b) => b.textContent === "Keep the name")!.click());
    expect(wasm.requests.at(-1)).toMatchObject({
      cmd: "humanoid_map",
      control: "tail_wag",
      stops: [0, 0, 0.5],
      nonstandard: true,
    });
    expect(view.container.querySelector("dialog")).toBeNull();
    expect(wasm.docs.get(session.id)!.humanoid[0]!.stops).toEqual([0, 0, 0.5]);

    // Kept once, the name is sent as nonstandard from then on.
    await enter(card(view.container, "tail_wag").querySelector<HTMLInputElement>("[aria-label='tail_wag stop at 0']")!, "0.1");
    expect(wasm.requests.at(-1)).toMatchObject({ cmd: "humanoid_map", nonstandard: true });
    expect(view.container.querySelector("dialog")).toBeNull();
    await view.unmount();
  });

  test("cancelling the nonstandard question sends nothing more", async () => {
    const { wasm, view } = await seeded((doc) => {
      doc.humanoid = [{ control: "tail_wag", param: doc.params[0]!.id, stops: [0, 0, 1], control_range: [-1, 1] }];
    });
    await enter(card(view.container, "tail_wag").querySelector<HTMLInputElement>("[aria-label='tail_wag stop at +1']")!, "0.5");
    const sent = wasm.requests.length;
    await run(() => [...view.container.querySelectorAll<HTMLButtonElement>("dialog button")].find((b) => b.textContent === "Cancel")!.click());
    expect(view.container.querySelector("dialog")).toBeNull();
    expect(wasm.requests).toHaveLength(sent);
    await view.unmount();
  });

  test("shows the humanoid warnings and marks the card whose param they concern", async () => {
    const { view } = await seeded((doc) => {
      const turn = doc.params[1]!.id;
      doc.humanoid = [
        { control: "head_yaw", param: turn, stops: [-30, 0, 30], control_range: [-1, 1] },
        { control: "mouth_smile", param: turn, stops: [-30, 0, 30], control_range: [-1, 1] },
      ];
      doc.extensionWarnings = [
        {
          key: "catchlight.humanoid",
          code: "catchlight.humanoid/shared-param",
          message: "controls head_yaw, mouth_smile all map onto Turn",
          subjects: [{ param: turn }],
        },
        { key: "catchlight.expressions", code: "x", message: "not ours", subjects: [] },
      ];
    });
    const shown = [...view.container.querySelectorAll("[data-catchlight-extension-warnings] [data-catchlight-warning]")];
    expect(shown.map((w) => w.textContent)).toEqual(["Controls head_yaw, mouth_smile all map onto Turn"]);
    expect(card(view.container, "head_yaw").hasAttribute("data-warned")).toBe(true);
    expect(card(view.container, "mouth_smile").hasAttribute("data-warned")).toBe(true);
    expect(card(view.container, "mouth_open").hasAttribute("data-warned")).toBe(false);
    expect(card(view.container, "head_yaw").querySelector("[data-catchlight-warning-mark]")?.getAttribute("aria-label")).toContain("all map onto Turn");
    await view.unmount();
  });

  test("humanoid data this build cannot read is reported, with nothing to edit", async () => {
    const { view } = await seeded((doc) => {
      doc.unread = ["catchlight.humanoid"];
    });
    expect(view.container.querySelector("[data-catchlight-extension-unread]")?.textContent).toContain("cannot read");
    expect(view.container.querySelector("[data-catchlight-control-card]")).toBeNull();
    expect(view.container.querySelector("select, input")).toBeNull();
    await view.unmount();
  });
});

describe("zones", () => {
  function row(container: HTMLElement, name: string): HTMLElement {
    const found = container.querySelector<HTMLElement>(`[data-catchlight-body-mark][data-zone="${name}"]`);
    if (!found) throw new Error(`no row for ${name}`);
    return found;
  }

  function button(row: HTMLElement, text: string): HTMLButtonElement {
    return [...row.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text)!;
  }

  function face(doc: FakeDoc) {
    doc.root.children.push(
      { id: "root/group-face", name: "Face", kind: "group", z_order: 0, enabled: true, children: [] },
      { id: "root/group-hair", name: "Hair", kind: "group", z_order: 0, enabled: true, children: [] },
    );
  }

  test("lists the standard zones unmarked, the full body as every part", async () => {
    const { view } = await seeded();
    const rows = [...view.container.querySelectorAll("[data-catchlight-zones] [data-catchlight-body-mark]")];
    expect(rows.map((r) => r.querySelector("[data-catchlight-body-mark-name]")?.textContent)).toEqual([
      "Head",
      "Face",
      "Full body",
    ]);
    expect(row(view.container, "head").textContent).toContain("Not marked");
    expect(row(view.container, "full_body").textContent).toContain("Every part");
    expect(view.container.querySelector("[data-catchlight-zones] [data-catchlight-hint]")?.textContent).toContain(
      "An unmarked full body is every part",
    );
    expect(button(row(view.container, "head"), "Use selection").disabled).toBe(true);
    expect(row(view.container, "head").querySelector<HTMLButtonElement>("[aria-label='Clear Head']")!.disabled).toBe(true);
    await view.unmount();
  });

  test("Use selection marks the selected node, Add extends, and clearing unmarks", async () => {
    const { session, wasm, view } = await seeded(face, { selected: "root/group-face" });
    await run(() => button(row(view.container, "head"), "Use selection").click());
    expect(wasm.requests.at(-1)).toEqual({
      id: expect.any(Number),
      session: session.id,
      cmd: "humanoid_mark_zone",
      zone: "head",
      nodes: ["root/group-face"],
      nonstandard: false,
    });
    const head = row(view.container, "head");
    expect(head.hasAttribute("data-marked")).toBe(true);
    expect([...head.querySelectorAll("[data-catchlight-body-mark-node]")].map((n) => n.textContent)).toEqual(["Face"]);
    expect(button(head, "Add").disabled).toBe(true);

    await run(() => row(view.container, "head").querySelector<HTMLButtonElement>("[aria-label='Clear Head']")!.click());
    expect(wasm.requests.at(-1)).toMatchObject({ cmd: "humanoid_unmark_zone", zone: "head" });
    expect(row(view.container, "head").hasAttribute("data-marked")).toBe(false);
    await view.unmount();
  });

  test("Add puts the selected node after the marked ones, and a marked node selects", async () => {
    const chosen: string[] = [];
    const { wasm, view } = await seeded(
      (doc) => {
        face(doc);
        doc.zones = [{ zone: "full_body", nodes: ["root/group-face"] }];
      },
      { selected: "root/group-hair", onSelectNode: (node) => chosen.push(node) },
    );
    await run(() => button(row(view.container, "full_body"), "Add").click());
    expect(wasm.requests.at(-1)).toMatchObject({
      cmd: "humanoid_mark_zone",
      zone: "full_body",
      nodes: ["root/group-face", "root/group-hair"],
    });
    const names = row(view.container, "full_body").querySelectorAll<HTMLButtonElement>("[data-catchlight-body-mark-node]");
    expect([...names].map((n) => n.textContent)).toEqual(["Face", "Hair"]);
    expect(names[1]!.hasAttribute("data-selected")).toBe(true);
    await run(() => names[0]!.click());
    expect(chosen).toEqual(["root/group-face"]);
    await view.unmount();
  });

  test("an added custom key is marked like any other, and clearing it removes its row", async () => {
    const { wasm, view } = await seeded(face, { selected: "root/group-face" });
    const input = () => view.container.querySelector<HTMLInputElement>("[aria-label='Custom zone key']")!;
    const add = () => input().form!.querySelector<HTMLButtonElement>("button")!;
    await enter(input(), "head");
    expect(add().disabled).toBe(true);
    await enter(input(), "mystudio.tail");
    const sent = wasm.requests.filter((r) => r.cmd === "humanoid_mark_zone").length;
    await run(() => add().click());
    expect(wasm.requests.filter((r) => r.cmd === "humanoid_mark_zone")).toHaveLength(sent);
    expect(input().value).toBe("");
    const tail = () => row(view.container, "mystudio.tail");
    expect(tail().querySelector("[data-catchlight-body-mark-name]")?.textContent).toBe("mystudio.tail");

    await run(() => button(tail(), "Use selection").click());
    expect(wasm.requests.at(-1)).toMatchObject({ cmd: "humanoid_mark_zone", zone: "mystudio.tail" });
    expect(tail().hasAttribute("data-marked")).toBe(true);
    await run(() => tail().querySelector<HTMLButtonElement>("[aria-label='Clear mystudio.tail']")!.click());
    expect(view.container.querySelector("[data-zone='mystudio.tail']")).toBeNull();
    await view.unmount();
  });

  test("one unknown word asks before it is kept, and is not asked about again", async () => {
    const { wasm, view } = await seeded(face, { selected: "root/group-face" });
    const input = view.container.querySelector<HTMLInputElement>("[aria-label='Custom zone key']")!;
    await enter(input, "tail");
    await run(() => input.form!.querySelector<HTMLButtonElement>("button")!.click());
    await run(() => button(row(view.container, "tail"), "Use selection").click());
    expect(row(view.container, "tail").hasAttribute("data-marked")).toBe(false);
    expect(document.body.textContent).toContain("add a dot");
    const keep = [...document.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent === "Keep the name",
    )!;
    await run(() => keep.click());
    expect(wasm.requests.at(-1)).toMatchObject({ zone: "tail", nonstandard: true });
    expect(row(view.container, "tail").hasAttribute("data-marked")).toBe(true);
    await run(() => button(row(view.container, "tail"), "Use selection").click());
    expect(wasm.requests.at(-1)).toMatchObject({ zone: "tail", nonstandard: true });
    await view.unmount();
  });
});

describe("landmarks", () => {
  function row(container: HTMLElement, name: string): HTMLElement {
    const found = container.querySelector<HTMLElement>(`[data-catchlight-body-mark][data-landmark="${name}"]`);
    if (!found) throw new Error(`no row for ${name}`);
    return found;
  }

  function torso(doc: FakeDoc) {
    doc.root.children.push(
      { id: "root/part-torso", name: "Torso", kind: "part", z_order: 0, enabled: true, children: [] },
      { id: "root/group-arms", name: "Arms", kind: "group", z_order: 0, enabled: true, children: [] },
    );
    doc.vertices["root/part-torso"] = 8;
  }

  const set = (r: HTMLElement) => r.querySelector<HTMLButtonElement>("[aria-label^='Set ']")!;
  const index = (r: HTMLElement) => r.querySelector<HTMLInputElement>("[data-catchlight-landmark-vertex-input]")!;

  test("lists chest and waist unmarked, and needs a selected part to set one", async () => {
    const { view } = await seeded(torso, { selected: "root/group-arms" });
    const rows = [...view.container.querySelectorAll("[data-catchlight-landmarks] [data-catchlight-body-mark]")];
    expect(rows.map((r) => r.querySelector("[data-catchlight-body-mark-name]")?.textContent)).toEqual([
      "Chest",
      "Waist",
    ]);
    const chest = row(view.container, "chest");
    expect(chest.textContent).toContain("Not marked");
    expect(index(chest).disabled).toBe(true);
    expect(set(chest).disabled).toBe(true);
    expect(chest.querySelector<HTMLButtonElement>("[aria-label='Clear Chest']")!.disabled).toBe(true);
    await view.unmount();
  });

  test("Set pins the landmark to the typed vertex of the selected part, and clearing unmarks", async () => {
    const { session, wasm, view } = await seeded(torso, { selected: "root/part-torso" });
    await enter(index(row(view.container, "chest")), "8");
    expect(set(row(view.container, "chest")).disabled).toBe(true);
    await enter(index(row(view.container, "chest")), "5");
    await run(() => set(row(view.container, "chest")).click());
    expect(wasm.requests.at(-1)).toEqual({
      id: expect.any(Number),
      session: session.id,
      cmd: "humanoid_mark_landmark",
      landmark: "chest",
      part: "root/part-torso",
      vertex: 5,
      nonstandard: false,
    });
    const chest = row(view.container, "chest");
    expect(chest.hasAttribute("data-marked")).toBe(true);
    expect(chest.querySelector("[data-catchlight-body-mark-node]")?.textContent).toBe("Torso");
    expect(chest.querySelector("[data-catchlight-landmark-vertex]")?.textContent).toBe("vertex 5");

    await run(() => chest.querySelector<HTMLButtonElement>("[aria-label='Clear Chest']")!.click());
    expect(wasm.requests.at(-1)).toMatchObject({ cmd: "humanoid_unmark_landmark", landmark: "chest" });
    expect(row(view.container, "chest").hasAttribute("data-marked")).toBe(false);
    await view.unmount();
  });

  test("a custom landmark is added, then set on the selected part", async () => {
    const { wasm, view } = await seeded(torso, { selected: "root/part-torso" });
    const input = view.container.querySelector<HTMLInputElement>("[aria-label='Custom landmark key']")!;
    await enter(input, "mystudio.tail_tip");
    await run(() => input.form!.querySelector<HTMLButtonElement>("button")!.click());
    const tip = () => row(view.container, "mystudio.tail_tip");
    await enter(index(tip()), "3");
    await run(() => set(tip()).click());
    expect(wasm.requests.at(-1)).toMatchObject({ landmark: "mystudio.tail_tip", vertex: 3 });
    expect(tip().hasAttribute("data-marked")).toBe(true);
    await view.unmount();
  });

  test("a landmark whose slot is gone says so", async () => {
    const { view } = await seeded((doc) => {
      torso(doc);
      doc.landmarks = [{ landmark: "waist", slot: null }];
    });
    expect(row(view.container, "waist").textContent).toContain("Slot removed");
    await view.unmount();
  });
});
