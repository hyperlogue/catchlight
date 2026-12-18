import type { ScenePlayer } from "@catchlight/player";
import assert from "node:assert/strict";
import type { Page } from "playwright-core";
import { assertPresentedCanvas } from "./presentation.ts";

export async function sceneDemo(page: Page, site: string, tier: string, screenshot: string) {
  await page.goto(`${site}?demo=scene&probe=1`);
  const canvas = page.locator("canvas[data-catchlight-viewport]");
  await canvas.waitFor();
  assert.equal(await page.locator(".tier-badge").getAttribute("data-tier"), tier);
  await assertPresentedCanvas(page, "Lighthouse Café", screenshot, { settleMs: 10000 });
  const playing = await page.evaluate(() => {
    const { player } = (globalThis as unknown as { __catchlightProbe: { player: ScenePlayer } }).__catchlightProbe;
    return [player.actor().playing()?.name, player.actor("hostess").playing()?.name, player.blurMode];
  });
  assert.deepEqual(playing, ["cafe_idle", "idle", "disk"]);

  const dolly = page.getByRole("slider", { name: "Dolly" });
  await dolly.fill("80");
  await page.waitForFunction(() => {
    const { player } = (globalThis as unknown as { __catchlightProbe: { player: ScenePlayer } }).__catchlightProbe;
    return Math.abs(player.camera.dolly - 0.08) < 0.0001;
  });
  const projection = await page.evaluate(() => {
    const { player } = (globalThis as unknown as { __catchlightProbe: { player: ScenePlayer } }).__catchlightProbe;
    const { layout, camera } = player.info;
    const plane = (layer: string) => layout.planes.find(p => p.layers.some(l => l.id === layer))!.id;
    const [x, y] = camera.center;
    const span = (layer: string) => player.canvasAt([x + 100, y], plane(layer))[0]
      - player.canvasAt([x, y], plane(layer))[0];
    return span("characters") / span("background");
  });
  assert(Math.abs(projection - 1.08) < 0.0001);
  await page.getByRole("button", { name: "Reset view" }).click();
  assert.equal(await dolly.inputValue(), "0");

  const box = await canvas.boundingBox();
  assert(box);
  await canvas.click({ position: { x: box.width * 0.2, y: box.height * 0.8 } });
  await page.getByRole("button", { name: "Tea", pressed: true }).waitFor();
  await page.getByRole("button", { name: "Close-up" }).click();
  // Both subjects sit on the same plane, on opposite sides of the counter.
  for (const direction of [-1, 1]) {
    if (direction > 0) await page.getByRole("button", { name: "Cat" }).click();
    await page.waitForFunction(sign => {
      const { player } = (globalThis as unknown as { __catchlightProbe: { player: ScenePlayer } }).__catchlightProbe;
      const camera = player.camera.current;
      return camera.center[0] * sign > 300 && camera.height < 700 && Math.abs(camera.focus_depth - 0.1) < 0.001;
    }, direction);
  }
}
