import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

import type { WasmEditor, WasmReplica } from "../wasm.js";

// `cargo xtask build-wasm` writes these; a bundler joins them, here by hand.
const glue = fileURLToPath(new URL("../../../wasm/catchlight_bg.js", import.meta.url));
const wasm = fileURLToPath(new URL("../../../wasm/catchlight_bg.wasm", import.meta.url));

export const wasmBuilt = existsSync(glue) && existsSync(wasm);

export interface EditorWasm {
  CatchlightEditor: new () => WasmEditor;
  Replica: new () => WasmReplica;
  room(request: string): string;
}

let loaded: Promise<EditorWasm> | undefined;

/**
 * Once for the whole test run: the glue is one module and keeps hold of the
 * instance it was given, so a second instance would strand the first's objects.
 */
export function loadWasm(): Promise<EditorWasm> {
  return (loaded ??= (async () => {
    const bg = await import(glue);
    const { instance } = await WebAssembly.instantiate(await Bun.file(wasm).arrayBuffer(), {
      "./catchlight_bg.js": bg,
    });
    bg.__wbg_set_wasm(instance.exports);
    (instance.exports.__wbindgen_start as () => void)();
    return bg as EditorWasm;
  })());
}
