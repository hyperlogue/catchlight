import { strict as assert } from "node:assert";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";
import { prepare, serve } from "../demo";

const root = resolve(import.meta.dir, "..");
const tmp = mkdtempSync(join(tmpdir(), "catchlight-tyrano-"));
const executablePath = process.env.CHROMIUM || Bun.which("chromium");
if (!executablePath) throw Error("Chromium required");
const browser = await chromium.launch({
  executablePath,
  args: ["--enable-unsafe-swiftshader", "--use-angle=swiftshader"],
});

const server = serve(await prepare(tmp));
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  const errors: string[] = [];
  page.on("pageerror", e => { console.error(e); errors.push(e.message); });
  page.on("console", msg => {
    if (msg.type() === "error" || msg.type() === "warning") console.log(msg.text());
    if (msg.type() === "error") errors.push(msg.text());
  });
  await page.addInitScript(() => {
    const read = AnalyserNode.prototype.getFloatTimeDomainData;
    window.voicedFrames = 0;
    AnalyserNode.prototype.getFloatTimeDomainData = function (buffer) {
      read.call(this, buffer);
      if (buffer.some(sample => Math.abs(sample) > 0.02)) window.voicedFrames++;
    };
  });
  await page.goto(server.url.href);
  const transfers = () => page.evaluate(() => {
    const entries = performance.getEntriesByType("resource") as PerformanceResourceTiming[];
    const models = entries.filter(entry => entry.name.endsWith(".clm"));
    return {
      requests: models.length,
      model: models.reduce((total, entry) => total + entry.encodedBodySize, 0),
      scene: entries.reduce((total, entry) => total + entry.encodedBodySize, 0),
    };
  });
  const canvases = page.locator("#tyrano_base canvas[data-catchlight]");
  const line = (text: string) => page.waitForFunction(text =>
    document.querySelector(".message0_fore")?.textContent?.includes(text)
    && !TYRANO.kag.stat.is_adding_text && !!document.querySelector(".img_next"), text);
  const checkPortraits = () => page.waitForFunction(() => {
    const portraits = document.querySelectorAll<HTMLCanvasElement>("canvas[data-catchlight-ready]");
    return portraits.length === 2 && Array.from(portraits).every(canvas => {
      const gl = canvas.getContext("webgl2")!;
      if (!gl.getParameter(gl.CURRENT_PROGRAM)) return false;
      const pixel = new Uint8Array(4);
      gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
      if (pixel[3] !== 0) throw Error("Opaque portrait background");
      gl.readPixels(canvas.width / 2, canvas.height * 0.7, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
      const error = gl.getError();
      if (error !== gl.NO_ERROR) throw Error("Character WebGL error " + error);
      if (pixel[3]! <= 200) throw Error("Missing face at center of portrait");
      return true;
    });
  });
  const advance = () => page.mouse.click(650, 600);
  const voice = async (text: string, buf: string) => {
    await page.evaluate(() => { window.voicedFrames = 0; });
    await advance();
    if (buf === "1") await mouth(true);
    await line(text);
    await page.waitForFunction(buf => !TYRANO.kag.tmp.map_se[buf]?.playing(), buf);
    assert.ok(await page.evaluate(() => window.voicedFrames >= 3), "Missing speech for " + text);
  };
  // The dark interior of Lan's mouth is visible only when her lips part.
  const mouth = (open: boolean) => page.waitForFunction(open => {
    const canvas = document.querySelector<HTMLCanvasElement>("canvas[data-catchlight-ready]");
    if (!canvas) return false;
    const gl = canvas.getContext("webgl2")!;
    const area = new Uint8Array(110 * 60 * 4);
    gl.readPixels(240, canvas.height - 383, 110, 60, gl.RGBA, gl.UNSIGNED_BYTE, area);
    let dark = 0;
    for (let i = 0; i < area.length; i += 4) {
      if (area[i + 1]! < 115 && area[i]! > area[i + 1]! + 35) dark++;
    }
    return open ? dark > 80 : dark < 15;
  }, open);
  await mouth(true);
  await line("Listen.");
  await mouth(false);
  const opening = await transfers();
  assert.ok(opening.model > 0 && opening.model < 3_300_000, "Expected a compressed model download");
  assert.equal(await canvases.count(), 1);
  await voice("wind feels nice.", "1");
  await mouth(false);
  await voice("気持ちいいですね。", "2");
  await checkPortraits();
  await page.screenshot({ path: join(root, "dist/dialogue.png") });
  const states = () => canvases.evaluateAll(list => list.map(c => JSON.parse(c.getAttribute("data-catchlight")!)));
  const saved = await states();
  assert.deepEqual(saved.map(s => [s.id, s.talking, s.expression]), [
    ["lan", false, "relaxed"], ["echo", true, "happy"],
  ]);
  await canvases.first().evaluate(async element => {
    const gl = (element as HTMLCanvasElement).getContext("webgl2")!;
    const extension = gl.getExtension("WEBGL_lose_context")!;
    await new Promise<void>((resolve, reject) => {
      element.addEventListener("webglcontextlost", event => {
        if (!event.defaultPrevented || element.hasAttribute("data-catchlight-ready")) {
          reject(Error("Lost context still ready"));
          return;
        }
        setTimeout(() => { extension.restoreContext(); resolve(); }, 100);
      }, { once: true });
      extension.loseContext();
    });
  });
  await checkPortraits();
  assert.deepEqual(await states(), saved);
  assert.equal((await transfers()).requests, 1);
  await page.evaluate(() => new Promise<void>(done => {
    TYRANO.kag.once("storage-quicksave", () => done());
    TYRANO.kag.menu.setQuickSave();
  }));
  await voice("风也很舒服。", "2");
  const scene = await transfers();
  assert.equal(scene.requests, 1, "Lan and Echo should share one model request");
  console.log("Encoded body bytes", { model: scene.model, opening: opening.scene, scene: scene.scene });
  await advance();
  await line("if I sing.");
  assert.equal(await canvases.count(), 1);
  await page.evaluate(() => TYRANO.kag.menu.loadQuickSave());
  await line("気持ちいいですね。");
  await checkPortraits();
  assert.deepEqual(await states(), saved);
  await page.evaluate(() => TYRANO.kag.ftag.startTag("skipstart", {}));
  const replay = page.getByText("Play again", { exact: true });
  await replay.waitFor();
  assert.equal(await canvases.count(), 0);
  await replay.click();
  await line("Listen.");
  await page.evaluate(() => {
    window.voicedFrames = 0;
    document.addEventListener("catchlight-touch", event => {
      window.touched = (event as CustomEvent).detail;
    }, { once: true });
  });
  await page.mouse.click(350, 270);
  await page.waitForFunction(() => window.touched?.id === "lan" && window.touched.parts.some(p => p.zones.includes("head")));
  await page.waitForFunction(() => window.voicedFrames >= 2);
  await advance();
  await line("wind feels nice.");
  await advance();
  // Tyrano's skip button sets the flag during text. The skipstart tag
  // only advances a scene that's already waiting for a click.
  await page.waitForFunction(() => {
    const { kag } = TYRANO;
    if (kag.tmp.map_se["1"] || !kag.tmp.map_se["2"]?.playing() || !kag.stat.is_adding_text) return false;
    kag.setSkip(true);
    return true;
  });
  await replay.waitFor();
  assert.equal(await canvases.count(), 0);
  await replay.click();
  await line("Listen.");
  assert.equal(await canvases.count(), 1);
  assert.deepEqual(errors, []);
  console.log("TyranoScript 6.03b: mouth movement, three voices, touch, save/load, skip, hide and replay passed");
} finally {
  server.stop(true);
  await browser.close();
  rmSync(tmp, { recursive: true, force: true });
}

declare global {
  interface Window {
    voicedFrames: number;
    touched?: { id: string; parts: { zones: string[] }[] };
  }
}

declare const TYRANO: {
  kag: {
    once(event: string, listener: () => void): void;
    menu: { setQuickSave(): void; loadQuickSave(): void };
    ftag: { startTag(name: string, params: object): void };
    setSkip(enabled: boolean): void;
    stat: { is_adding_text: boolean };
    tmp: { map_se: Record<string, { playing(): boolean }> };
  };
};
