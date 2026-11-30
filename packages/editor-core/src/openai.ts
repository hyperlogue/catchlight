/**
 * Draws expression art from this tab. The page calls OpenAI itself, so the key
 * stays in this browser and goes nowhere else.
 */

import type { ApiKeySource, Command } from "./protocol.gen.js";
import type { Attachment, OkReply, OkReplyWithPayload } from "./backend.js";
import { ProtocolError } from "./backend.js";
import type { ArtRequest } from "./wasm.js";

const SERVICE = "https://api.openai.com/v1/images/edits";
const KEY = "catchlight.openai-key";
const MODEL = "catchlight.openai-model";

/** `localStorage`, or a stand-in. */
export type Settings = Pick<globalThis.Storage, "getItem" | "setItem" | "removeItem">;

export type PageFetch = (url: string, init: RequestInit) => Promise<Response>;

export class OpenAi {
  #settings: Settings;
  #fetch: PageFetch;
  #model: string;

  constructor(defaultModel: string, settings: Settings, doFetch: PageFetch) {
    this.#model = defaultModel;
    this.#settings = settings;
    this.#fetch = doFetch;
  }

  status(): OkReply {
    const key: ApiKeySource = this.#settings.getItem(KEY) ? "saved" : "missing";
    const model = this.#settings.getItem(MODEL) ?? this.#model;
    return { body: { result: "image_model", model, key } };
  }

  change(
    command: Extract<Command, { cmd: "image_model_set" }>,
    attachments: readonly Attachment[],
  ): OkReply {
    const sent = attachments.find(([name]) => name === "openai_key");
    const key = sent && new TextDecoder().decode(sent[1]).trim();
    if (key !== undefined && !/^[\x21-\x7e]+$/.test(key)) {
      throw refused("that is not an OpenAI API key");
    }
    const model = command.model?.trim();
    if (model !== undefined) this.#keep(MODEL, model === this.#model ? "" : model);
    if (command.remove_key) this.#keep(KEY, "");
    if (key !== undefined) this.#keep(KEY, key);
    return this.status();
  }

  async draw(
    art: Extract<Command, { cmd: "expression_art_draw" }>["art"],
    request: ArtRequest,
  ): Promise<OkReplyWithPayload> {
    const key = this.#settings.getItem(KEY);
    if (!key) throw refused("save an OpenAI API key first");
    const form = new FormData();
    form.set("prompt", request.prompt);
    form.set("model", this.#settings.getItem(MODEL) ?? this.#model);
    form.set("n", "1");
    form.set("quality", "high");
    form.set("size", request.size);
    const picture = new Blob([request.picture as Uint8Array<ArrayBuffer>], { type: "image/png" });
    form.set("image[]", picture, "reference.png");

    let response: Response;
    let reply: Reply | undefined;
    try {
      response = await this.#fetch(SERVICE, {
        method: "POST",
        headers: { authorization: `Bearer ${key}` },
        body: form,
      });
      reply = (await response.json().catch(() => undefined)) as Reply | undefined;
    } catch (cause) {
      throw refused(`the image edit failed: ${String(cause)}`);
    }
    // OpenAI's own message quotes part of the key.
    if (response.status === 401) throw refused("OpenAI did not accept the API key");
    if (!response.ok) {
      const reason = reply?.error?.message ?? "no reason given";
      throw refused(`the image edit failed: ${reason} (status ${response.status})`);
    }
    const drawn = reply?.data?.[0]?.b64_json;
    if (!drawn) throw refused("the image edit returned no picture");
    const payload = Uint8Array.from(atob(drawn), (char) => char.charCodeAt(0));
    return { body: { result: "expression_art", art }, payload };
  }

  #keep(name: string, value: string): void {
    if (value === "") this.#settings.removeItem(name);
    else this.#settings.setItem(name, value);
  }
}

interface Reply {
  data?: Array<{ b64_json?: string }>;
  error?: { message?: string };
}

function refused(message: string): ProtocolError {
  return new ProtocolError({ code: "bad_request", message });
}

/** Browsers that block storage throw on access; those keep it for this visit. */
export function pageSettings(): Settings {
  try {
    globalThis.localStorage.getItem(KEY);
    return globalThis.localStorage;
  } catch {
    const kept = new Map<string, string>();
    return {
      getItem: (name) => kept.get(name) ?? null,
      setItem: (name, value) => void kept.set(name, value),
      removeItem: (name) => void kept.delete(name),
    };
  }
}
