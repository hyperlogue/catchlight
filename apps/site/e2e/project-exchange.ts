import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import type { Editor } from "@catchlight/editor-core";
import type { Page } from "playwright-core";

import { closeCurrent, openModel, selectNode } from "./model.ts";

type Step = (name: string, work: () => Promise<void>) => Promise<void>;

/**
 * A `.clp` the command line made opens in the tab, and the one the tab
 * writes back is a Project the command line reads. `PROJECT_FILE` is the
 * first and `PROJECT_CLI` the `catchlight-cli` to read the second with.
 */
export async function projectExchange(page: Page, step: Step) {
  const made = process.env.PROJECT_FILE;
  const cli = process.env.PROJECT_CLI;
  if (!made || !cli) return;
  if ((await page.locator("[data-catchlight-backend]").textContent()) !== "in-tab") return;

  await step("a .clp goes from the command line to the tab and back", async () => {
    const current = () => page.evaluate(async () => {
      const { editor } = (globalThis as unknown as { __catchlightProbe: { editor: Editor } }).__catchlightProbe;
      const id = Number(document.querySelector("[data-catchlight-session][data-current]")?.getAttribute("data-session"));
      const session = editor.session(id)!;
      return {
        info: (await editor.listSessions()).find((s) => s.session === id),
        revision: session.getRevision(),
        x: session.nodeInfo("face")?.translate[0],
      };
    });

    await openModel(page, made);
    await page.locator('[data-catchlight-node][data-node="face"]').waitFor();
    const opened = await current();
    const key = opened.info?.file;
    assert(key && key.endsWith(".clp"), `the file opens as a project, not ${key}`);
    assert.equal(opened.info?.dirty, false);
    assert.equal(opened.info?.read_only, undefined);

    await selectNode(page, "face");
    await page
      .locator('[data-catchlight-panel="right"]')
      .getByRole("button", { name: "Properties", exact: true })
      .click();
    const x = page.getByRole("spinbutton", { name: "Translate x", exact: true });
    const restore = await page.evaluateHandle(() => {
      const transaction = IDBDatabase.prototype.transaction;
      IDBDatabase.prototype.transaction = function (...args) {
        if (args[1] === "readwrite" && this.name.startsWith("catchlight-project:")) {
          throw new DOMException("Storage is full", "QuotaExceededError");
        }
        return transaction.apply(this, args);
      };
      return () => { IDBDatabase.prototype.transaction = transaction; };
    });
    let premature = false;
    const downloaded = () => { premature = true; };
    page.on("download", downloaded);
    try {
      await x.fill("7");
      await x.press("Enter");
      await page.waitForFunction((before) => {
        const { editor } = (globalThis as unknown as { __catchlightProbe: { editor: Editor } }).__catchlightProbe;
        const id = Number(document.querySelector("[data-catchlight-session][data-current]")?.getAttribute("data-session"));
        return (editor.session(id)?.getRevision() ?? 0) > before;
      }, opened.revision);

      await page.keyboard.press("Control+k");
      const commands = page.getByRole("dialog", { name: "Command palette", exact: true });
      await commands.getByRole("combobox", { name: "Search commands and nodes", exact: true }).fill("Download project");
      await page.keyboard.press("Enter");
      const notice = page.getByRole("alert").filter({ hasText: "Storage is full" }).filter({ hasText: "Retry download" });
      await notice.waitFor();
      assert((await notice.textContent())?.includes(key));
      assert.equal((await current()).info?.dirty, true);
      assert.equal(premature, false);
    } finally {
      page.off("download", downloaded);
      await restore.evaluate((reset) => reset());
      await restore.dispose();
    }

    const downloading = page.waitForEvent("download");
    await page.getByRole("button", { name: "Retry download" }).click();
    const download = await downloading;
    assert.equal((await current()).info?.dirty, false);
    assert(download.suggestedFilename().endsWith(".clp"), download.suggestedFilename());
    const dir = mkdtempSync(join(tmpdir(), "catchlight-exchange-"));
    const written = join(dir, "from-the-tab.clp");
    await download.saveAs(written);

    const check = Bun.spawnSync([cli, "project", "check", written]);
    assert.equal(check.exitCode, 0, `${check.stdout}${check.stderr}`);
    const model = join(dir, "from-the-tab.clm");
    const exported = Bun.spawnSync([cli, "project", "export", written, "--out", model]);
    assert.equal(exported.exitCode, 0, `${exported.stdout}${exported.stderr}`);

    await closeCurrent(page);
    await openModel(page, model);
    await page.locator('[data-catchlight-node][data-node="face"]').waitFor();
    assert.equal((await current()).x, 7, "the model the command line exports holds the tab's edit");
  });
}
