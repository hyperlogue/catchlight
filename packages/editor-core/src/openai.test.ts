import { describe, expect, test } from "bun:test";

import type { Attachment } from "./backend.js";
import { Editor } from "./editor.js";
import { FakeEditor, fakeWasm } from "./fakes.js";
import { InTabBackend } from "./in-tab.js";
import { MemoryStorage } from "./storage.js";

const KEY = "test-Zq7Xw9Kv3Jm5";

async function drawing(answer: () => Response) {
  const kept = new Map<string, string>();
  const sent: Array<{ url: string; init: RequestInit }> = [];
  const wasm = new FakeEditor();
  const backend = new InTabBackend(wasm, new MemoryStorage(), {
    settings: {
      getItem: (name) => kept.get(name) ?? null,
      setItem: (name, value) => void kept.set(name, value),
      removeItem: (name) => void kept.delete(name),
    },
    fetch: (url, init) => {
      sent.push({ url, init });
      return Promise.resolve(answer());
    },
  });
  const editor = await Editor.create(fakeWasm().module, backend);
  const artwork: Attachment[] = [["psd", new Uint8Array([1, 2])]];
  return { editor, kept, sent, wasm, layers: { title: "akari", artwork } };
}

const pictured = () => Response.json({ data: [{ b64_json: btoa("a png") }] });

describe("drawing expression art in this tab", () => {
  test("sends the prepared picture to OpenAI with the saved key and model", async () => {
    const { editor, sent, layers, wasm } = await drawing(pictured);
    expect(await editor.imageModel()).toEqual({ model: "default-model", key: "missing" });
    const told = await editor.setImageModel({ key: ` ${KEY}\n`, model: "other-model" });
    expect(told).toEqual({ model: "other-model", key: "saved" });

    const drawn = await editor.drawExpressionArt("mouth_sheet", layers);

    expect(new TextDecoder().decode(drawn)).toBe("a png");
    expect(sent).toHaveLength(1);
    const { url, init } = sent[0]!;
    expect(url).toBe("https://api.openai.com/v1/images/edits");
    expect(init.headers).toEqual({ authorization: `Bearer ${KEY}` });
    const form = init.body as FormData;
    const fields = ["prompt", "model", "n", "quality", "size"].map((name) => form.get(name));
    expect(fields).toEqual(["nine mouths", "other-model", "1", "high", "1536x1024"]);
    const image = form.get("image[]") as unknown as File;
    expect(new Uint8Array(await image.arrayBuffer())).toEqual(new Uint8Array([1]));
    expect(wasm.requests).toEqual([]);
  });

  test("prepares the picture once for the same artwork", async () => {
    const { editor, sent, layers, wasm } = await drawing(pictured);
    await editor.setImageModel({ key: KEY });
    await editor.drawExpressionArt("mouth_sheet", layers);
    await editor.drawExpressionArt("mouth_sheet", layers);
    expect(wasm.prepared).toHaveLength(1);

    const artwork: Attachment[] = [["psd", new Uint8Array([1, 2])]];
    await editor.drawExpressionArt("mouth_sheet", { title: "other", artwork });
    expect(wasm.prepared).toHaveLength(2);
    expect(sent).toHaveLength(3);
  });

  test("artwork with nothing to draw from is refused before anything is sent", async () => {
    const { editor, sent, layers, wasm } = await drawing(pictured);
    await editor.setImageModel({ key: KEY });
    wasm.expressionArtRequests = () => ({ mouth_sheet: "no mouth to draw from" });
    await expect(editor.drawExpressionArt("mouth_sheet", layers)).rejects.toThrow("no mouth");
    expect(sent).toEqual([]);
  });

  test("a key is needed, can be removed, and must be one word", async () => {
    const { editor, kept, sent, layers } = await drawing(pictured);
    await expect(editor.drawExpressionArt("mouth_sheet", layers)).rejects.toThrow("API key first");
    for (const key of ["", "two words"]) {
      await expect(editor.setImageModel({ key })).rejects.toThrow("not an OpenAI API key");
    }
    expect(kept.size).toBe(0);
    await editor.setImageModel({ key: KEY });
    expect(await editor.setImageModel({ removeKey: true })).toMatchObject({ key: "missing" });
    expect(kept.size).toBe(0);
    expect(sent).toEqual([]);
  });

  test("a refusal is told without the key", async () => {
    const cases: Array<[() => Response, string]> = [
      [
        () => Response.json({ error: { message: `bad key ${KEY}` } }, { status: 401 }),
        "OpenAI did not accept the API key",
      ],
      [
        () => Response.json({ error: { message: "no drawing" } }, { status: 400 }),
        "the image edit failed: no drawing (status 400)",
      ],
      [
        () => new Response("<html>", { status: 500 }),
        "the image edit failed: no reason given (status 500)",
      ],
      [() => Response.json({ data: [] }), "the image edit returned no picture"],
      [
        () => {
          throw new TypeError("Failed to fetch");
        },
        "the image edit failed: TypeError: Failed to fetch",
      ],
    ];
    for (const [answer, wanted] of cases) {
      const { editor, layers } = await drawing(answer);
      await editor.setImageModel({ key: KEY });
      const failure: unknown = await editor
        .drawExpressionArt("mouth_sheet", layers)
        .catch((cause: unknown) => cause);
      expect((failure as Error).message).toBe(wanted);
    }
  });
});
