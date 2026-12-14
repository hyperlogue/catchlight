import { strict as assert } from "node:assert";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { prepare, serve } from "../demo";

const executablePath = process.env.CHROMIUM || Bun.which("chromium");
if (!executablePath) throw Error("Chromium required");
const bundle = await Bun.build({
  entrypoints: ["tests/reference.ts"], target: "browser", format: "esm",
});
if (!bundle.success) throw new AggregateError(bundle.logs);
const server = serve(await prepare("dist/demo"));
const browser = await chromium.launch({
  executablePath,
  args: ["--enable-unsafe-swiftshader", "--use-angle=swiftshader", "--disable-features=WebGPUService"],
});
try {
  const page = await browser.newPage();
  await page.route("**/compare", route => route.fulfill({ contentType: "text/html", body: "<!DOCTYPE html><body>" }));
  await page.route("**/reference.js", async route => route.fulfill({
    contentType: "text/javascript", body: await bundle.outputs[0]!.text(),
  }));
  await page.route("**/original.clm", route => route.fulfill({
    path: join(import.meta.dir, "../../../assets/characters/lan-hero.clm"),
  }));
  const groups = ["nested_composite", "composite_blit_uniforms", "composite_masks", "blend_modes_composite"];
  for (const fixture of groups) {
    await page.route("**/" + fixture + ".clm", route => route.fulfill({
      path: join(import.meta.dir, "../../../tests/models", fixture + ".clm"),
    }));
  }
  for (const file of ["player_bg.js", "player_bg.wasm"]) {
    await page.route("**/" + file, route => route.fulfill({ path: join(import.meta.dir, "../../wasm", file) }));
  }
  await page.goto(server.url.href + "compare");
  const report = await page.evaluate(async fixtures => {
    const path = "/reference.js";
    const test: typeof import("./reference") = await import(path);
    return test.compare(fixtures);
  }, groups);
  console.log(JSON.stringify(report, null, 2));
  for (const error of report.errors) {
    assert.ok(error.frame < 0.5 && (error.mouth === undefined || error.mouth < 0.5), "Divergent pose " + error.shape);
  }
} finally {
  server.stop(true);
  await browser.close();
}
