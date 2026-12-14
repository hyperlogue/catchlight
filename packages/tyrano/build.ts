import { execFileSync } from "node:child_process";
import { mkdir, copyFile, mkdtemp, rm } from "node:fs/promises";

process.chdir(import.meta.dir);
const bundle = await Bun.build({
  entrypoints: ["src/index.ts"],
  target: "browser",
  format: "iife",
  // Tyrano executes loadjs as a classic script. The WASM URL is supplied at runtime.
  define: { "import.meta.url": "document.baseURI" },
  minify: true,
});
if (!bundle.success) throw new AggregateError(bundle.logs, "Bundling Catchlight");
await mkdir("dist", { recursive: true });
const stage = await mkdtemp("dist/stage-");
try {
  const out = stage + "/catchlight";
  await mkdir(out);
  await Bun.write(out + "/catchlight.js", bundle.outputs[0]!);
  await copyFile("../wasm/mesh_bg.wasm", out + "/mesh_bg.wasm");
  for (const name of ["init.ks", "catchlight.builder.js"]) {
    await copyFile("plugin/" + name, out + "/" + name);
  }
  await copyFile("node_modules/tiny-pinyin/LICENSE", out + "/LICENSE-tiny-pinyin");
  for (const name of ["LICENSE-APACHE", "LICENSE-MIT", "THIRD-PARTY-NOTICES.md"]) {
    await copyFile("../../" + name, out + "/" + name);
  }
  execFileSync("python3", ["-m", "zipfile", "-c", "../catchlight.zip", "catchlight"], { cwd: stage });
  await copyFile("dist/catchlight.zip", "dist/catchlight.tbp");
} finally {
  await rm(stage, { recursive: true });
}
