import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

import type { ClpModule } from "../clp.js";

// `cargo xtask build-wasm` writes these; a bundler joins them, here by hand.
const glue = fileURLToPath(new URL("../../../wasm/clp_bg.js", import.meta.url));
const wasm = fileURLToPath(new URL("../../../wasm/clp_bg.wasm", import.meta.url));

export const clpBuilt = existsSync(glue) && existsSync(wasm);

let loaded: Promise<ClpModule> | undefined;

/**
 * Once for the whole test run: the glue is one module and keeps hold of the
 * instance it was given, so a second instance would strand the first's objects.
 */
export function loadClp(): Promise<ClpModule> {
  return (loaded ??= (async () => {
    const bg = await import(glue);
    const { instance } = await WebAssembly.instantiate(await Bun.file(wasm).arrayBuffer(), {
      "./clp_bg.js": bg,
    });
    bg.__wbg_set_wasm(instance.exports);
    (instance.exports.__wbindgen_start as () => void)();
    return bg as ClpModule;
  })());
}
