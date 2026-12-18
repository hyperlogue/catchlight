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
