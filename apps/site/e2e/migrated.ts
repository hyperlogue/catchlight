import assert from "node:assert/strict";
import { FORMAT5_MODEL, openModel } from "./model.ts";
import type { Editor } from "@catchlight/editor-core";
import type { Page } from "playwright-core";

type Step = (name: string, work: () => Promise<void>) => Promise<void>;

/** What the editor says on opening `tests/models/legacy/format5_spines.clm`. */
const WARNINGS = [
  'Removed 4 spines, "Body" (body), "Arm" (arm), "Tail" (tail) and 1 more: this version of Catchlight has no spine nodes.',
  'The art beneath 3 spines, "Body" (body), "Arm" (arm) and "Head" (head), no longer bends. The 3 nodes directly beneath them moved up, each to its nearest ancestor that remains.',
  'Dropped 1 binding on spine "Body" (body); its params stay in the model.',
];

export async function migrated(page: Page, step: Step, shots: string, tag: string) {
  await step("a format-5 model opens with one notice, its warnings listed and its spines gone", async () => {
    await openModel(page, FORMAT5_MODEL);
    await page.locator("[data-catchlight-notice]").waitFor({ timeout: 15000 });
    assert.equal(await page.locator("[data-catchlight-toast]").count(), 1, "one notice");
    assert.equal(
      (await page.locator("[data-catchlight-notice]").textContent())?.trim(),
      `${WARNINGS[0]} (2 more in the Model tab.)`,
    );

    const tree = await page.evaluate(() => {
      const { editor } = (globalThis as unknown as { __catchlightProbe: { editor: Editor } }).__catchlightProbe;
      const id = Number(document.querySelector("[data-catchlight-session][data-current]")!.getAttribute("data-session"));
      const session = editor.session(id)!;
      return {
        openWarnings: session.openWarnings,
        parts: ["torso", "hand", "face"].map((node) => {
          const info = session.nodeInfo(node);
          return [node, info?.kind, info?.parent];
        }),
        spines: ["body", "arm", "tail", "head"].filter((node) => session.nodeInfo(node)),
      };
    });
    assert.deepEqual(tree.openWarnings, WARNINGS);
    assert.deepEqual(tree.parts, [
      ["torso", "part", "root"],
      ["hand", "part", "root"],
      ["face", "part", "root"],
    ]);
    assert.deepEqual(tree.spines, [], "no spine survives");
    for (const node of ["torso", "hand", "face"]) {
      await page.locator(`[data-catchlight-node][data-node="${node}"]`).first().waitFor();
    }
    assert.equal(await page.locator('[data-catchlight-node][data-node="body"]').count(), 0);

    await page.getByRole("button", { name: "Arrange", exact: true }).click();
    await page.locator('[data-catchlight-panel="right"] [data-catchlight-panel-tabs] > button', { hasText: "Model" }).click();
    await page.locator("[data-catchlight-panel=\"right\"] [data-catchlight-warning]").first().waitFor();
    const listed = await page
      .locator('[data-catchlight-panel="right"] [data-catchlight-warning]')
      .evaluateAll((rows) => rows.map((row) => row.textContent?.trim()));
    assert.deepEqual(listed, WARNINGS, "the Model tab lists each warning once");
    await page.screenshot({ path: `${shots}/${tag}-format5.png` });
  });
}
