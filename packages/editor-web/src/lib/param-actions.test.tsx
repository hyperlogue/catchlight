import "./test/setup.js";

import { describe, expect, test } from "bun:test";
import type { ParamInfo, Request, SessionEditCommand } from "@catchlight/editor-core";
import { act } from "react";

import { EditorProvider, ParamAdd, ParamFields, ParamKeys } from "./index.js";
import { fire, harness, mount, run } from "./test/harness.js";

const yaw = (): SessionEditCommand => ({
  cmd: "param_add",
  name: "head:yaw",
  min: -1,
  max: 1,
  default: 0,

});

// The tab itself lists sessions and places each at its first edit.
const TAB_OWN = new Set(["session_create", "session_list", "session_save"]);

function sent(requests: Request[]): Request[] {
  return requests.filter((request) => !TAB_OWN.has(request.cmd));
}

function last(requests: Request[]): Request {
  const request = sent(requests).at(-1);
  if (!request) throw new Error("nothing was sent");
  return request;
}

describe("editing params", () => {
  test("the add form sends one param_add with the range it was given", async () => {
    const { editor, wasm } = await harness();
    const session = await editor.newSession();

    const view = await mount(
      <EditorProvider editor={editor}>
        <ParamAdd.Root session={session} />
      </EditorProvider>,
    );

    const field = (name: string): HTMLInputElement =>
      view.container.querySelector(`[data-catchlight-param-add-${name}]`) as HTMLInputElement;
    field("name").value = "head:yaw";
    await fire(field("name"), new Event("input", { bubbles: true }));
    field("min").value = "-2";
    await fire(field("min"), new Event("input", { bubbles: true }));
    field("max").value = "2";
    await fire(field("max"), new Event("input", { bubbles: true }));
    field("default").value = "0.5";
    await fire(field("default"), new Event("input", { bubbles: true }));

    const submit = view.container.querySelector(
      "[data-catchlight-param-add-submit]",
    ) as HTMLButtonElement;
    await act(async () => {
      submit.click();
    });

    expect(last(wasm.requests)).toMatchObject({
      cmd: "param_add",
      name: "head:yaw",
      min: -2,
      max: 2,
      default: 0.5,

    });
    expect(field("name").value).toBe("");
    await view.unmount();
  });

  test("renaming, re-ranging and deleting each send one command", async () => {
    const { editor, wasm } = await harness();
    const session = await editor.newSession();
    await run(() => session.send(yaw()));
    const param = session.params()[0] as ParamInfo;

    const view = await mount(
      <EditorProvider editor={editor}>
        <ParamFields.Root session={session} param={param} />
      </EditorProvider>,
    );

    const name = view.container.querySelector(
      "[data-catchlight-param-rename]",
    ) as HTMLInputElement;
    expect(name.value).toBe("head:yaw");
    name.value = "head:turn";
    await fire(name, new Event("focusout", { bubbles: true }));
    expect(last(wasm.requests)).toMatchObject({
      cmd: "param_set",
      param: param.id,
      name: "head:turn",
      min: null,
      max: null,
      default: null,
    });

    const max = view.container.querySelector(
      "[data-catchlight-param-field=max]",
    ) as HTMLInputElement;
    max.value = "3";
    await fire(max, new Event("focusout", { bubbles: true }));
    expect(last(wasm.requests)).toMatchObject({ cmd: "param_set", max: 3, name: null });

    const before = sent(wasm.requests).length;
    max.value = String(param.max);
    await fire(max, new Event("focusout", { bubbles: true }));
    expect(sent(wasm.requests).length).toBe(before);

    const remove = view.container.querySelector(
      "[data-catchlight-param-delete]",
    ) as HTMLButtonElement;
    await act(async () => {
      remove.click();
    });
    expect(last(wasm.requests)).toMatchObject({ cmd: "param_delete", param: param.id });
    await view.unmount();
  });
});

describe("the keypoint strip", () => {
  test("clicking a marker poses the param and sends nothing", async () => {
    const { editor, wasm } = await harness();
    const session = await editor.newSession();
    await run(() => session.send(yaw()));
    const param = session.params()[0] as ParamInfo;

    const view = await mount(
      <EditorProvider editor={editor}>
        <ParamKeys.Root session={session} param={param} />
      </EditorProvider>,
    );

    const markers = [...view.container.querySelectorAll("[data-catchlight-param-key]")];
    expect(markers.length).toBe(3);
    expect(markers.map((m) => m.getAttribute("data-editable"))).toEqual([null, null, null]);

    const commands = sent(wasm.requests).length;
    await act(async () => {
      (markers[2] as HTMLButtonElement).click();
    });

    expect(session.paramValue(param.id)).toBe(1);
    expect(sent(wasm.requests).length).toBe(commands);
    await view.unmount();
  });

  test("insert keys at the pose, and delete the one it is standing on", async () => {
    const { editor, wasm } = await harness();
    const session = await editor.newSession();
    await run(() => session.send(yaw()));
    const param = session.params()[0] as ParamInfo;
    await run(() => session.send({ cmd: "binding_add", node: "root", target: "tx", param: param.id, key_positions: [[0, 0.5, 1]] }));
    const binding = session.bindings("root")[0]!;

    const view = await mount(
      <EditorProvider editor={editor}>
        <ParamKeys.Root session={session} param={param} binding={binding} node="root" />
      </EditorProvider>,
    );

    const insert = view.container.querySelector(
      "[data-catchlight-param-key-insert]",
    ) as HTMLButtonElement;
    const remove = view.container.querySelector(
      "[data-catchlight-param-key-delete]",
    ) as HTMLButtonElement;

    expect(insert.disabled).toBe(true);
    expect(remove.disabled).toBe(false);

    await run(() => session.setParam(param.id, 0.5));
    expect(insert.disabled).toBe(false);
    expect(remove.disabled).toBe(true);

    await act(async () => {
      insert.click();
    });
    expect(last(wasm.requests)).toMatchObject({
      cmd: "binding_key_insert",
      param: param.id,
      value: 0.75,
    });

    await run(() => session.setParam(param.id, 0));
    await act(async () => {
      remove.click();
    });
    expect(last(wasm.requests)).toMatchObject({
      cmd: "binding_key_delete",
      param: param.id,
      index: 1,
    });
    await view.unmount();
  });

  test("dragging a marker is one binding_key_move, on release", async () => {
    const { editor, wasm } = await harness();
    const session = await editor.newSession();
    await run(() => session.send(yaw()));
    const param = session.params()[0] as ParamInfo;
    await run(() => session.send({ cmd: "binding_add", node: "root", target: "tx", param: param.id, key_positions: [[0, 0.5, 1]] }));
    const binding = session.bindings("root")[0]!;

    const restore = stubTrack(200);
    try {
      const view = await mount(
        <EditorProvider editor={editor}>
          <ParamKeys.Root session={session} param={param} binding={binding} node="root" />
        </EditorProvider>,
      );
      const marker = view.container.querySelectorAll(
        "[data-catchlight-param-key]",
      )[1] as HTMLElement;
      const commands = sent(wasm.requests).length;

      await fire(marker, pointer("pointerdown", 100));
      await fire(marker, pointer("pointermove", 150));
      expect(sent(wasm.requests).length).toBe(commands);

      await fire(marker, pointer("pointerup", 150));
      expect(last(wasm.requests)).toMatchObject({
        cmd: "binding_key_move",
        param: param.id,
        index: 1,
        value: 0.75,
      });
      await view.unmount();
    } finally {
      restore();
    }
  });
});

function pointer(type: string, x: number): Event {
  const event = new Event(type, { bubbles: true }) as Event & {
    clientX: number;
    pointerId: number;
  };
  Object.defineProperty(event, "clientX", { value: x });
  Object.defineProperty(event, "pointerId", { value: 1 });
  return event;
}

// A 200px strip at the left edge; stubs pointer capture, which happy-dom lacks.
function stubTrack(width: number): () => void {
  const rect = Element.prototype.getBoundingClientRect;
  const capture = Element.prototype.setPointerCapture;
  const release = Element.prototype.releasePointerCapture;
  const has = Element.prototype.hasPointerCapture;
  Element.prototype.getBoundingClientRect = function box(): DOMRect {
    return {
      x: 0,
      y: 0,
      left: 0,
      top: 0,
      width,
      height: 12,
      right: width,
      bottom: 12,
      toJSON: () => ({}),
    } as DOMRect;
  };
  Element.prototype.setPointerCapture = function noop(): void {};
  Element.prototype.releasePointerCapture = function noop(): void {};
  Element.prototype.hasPointerCapture = function no(): boolean {
    return false;
  };
  return () => {
    Element.prototype.getBoundingClientRect = rect;
    Element.prototype.setPointerCapture = capture;
    Element.prototype.releasePointerCapture = release;
    Element.prototype.hasPointerCapture = has;
  };
}
