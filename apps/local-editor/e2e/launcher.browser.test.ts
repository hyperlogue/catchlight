/**
 * The downloadable editor end to end. Needs the launcher built with its page
 * compiled in:
 *
 * ```text
 * cargo xtask bundle-ui --debug && cargo build -p catchlight-editor
 * bun run --filter catchlight-local-editor e2e
 *   CATCHLIGHT_EDITOR_BIN=<exe>  overrides target/debug/catchlight-editor
 *   CHROMIUM=<exe>               overrides the `chromium` on PATH
 * ```
 */
import { expect, test } from "bun:test";
import { existsSync } from "node:fs";
import { mkdtemp, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const exe = process.env.CATCHLIGHT_EDITOR_BIN ?? join(root, "target/debug/catchlight-editor");
const browserExe = process.env.CHROMIUM ?? Bun.which("chromium");
const model = join(root, "tests/models/blend_modes.clm");

test.skipIf(!browserExe || !existsSync(exe))(
  "an agent's session and edits reach the tab the launcher serves",
  async () => {
    const dir = await mkdtemp(join(tmpdir(), "catchlight-launcher-"));
    const connection = join(dir, "connection.json");
    const env = {
      ...process.env,
      CATCHLIGHT_EDITOR_CONNECTION: connection,
      XDG_RUNTIME_DIR: dir,
      XDG_CACHE_HOME: join(dir, "cache"),
      CATCHLIGHT_KEEP: join(dir, "kept"),
    };
    const cli = (...args: string[]) => {
      const run = Bun.spawnSync([exe, ...args], { env, stderr: "pipe" });
      const out = run.stdout.toString();
      if (run.exitCode !== 0) throw new Error(`${args.join(" ")}: ${run.stderr.toString()}${out}`);
      return out;
    };

    const server = Bun.spawn([exe, "--no-open", "--port", "0", "--root", dirname(model)], { env, stderr: "pipe" });
    const browser = await chromium.launch({
      executablePath: browserExe!,
      headless: true,
      args: ["--no-sandbox", "--disable-dev-shm-usage", "--disable-gpu"],
    });
    try {
      const deadline = Date.now() + 30_000;
      while (!existsSync(connection)) {
        if (Date.now() > deadline) throw new Error("the launcher never wrote its connection file");
        await Bun.sleep(50);
      }
      const { url, token } = JSON.parse(await readFile(connection, "utf8")) as { url: string; token: string };
      // The launcher keeps its token off unauthenticated routes.
      expect((await fetch(`${url}/token`)).status).toBe(401);
      if ((await fetch(url)).status !== 200) {
        throw new Error(`${exe} serves no page; run \`cargo xtask bundle-ui\` and rebuild it`);
      }

      const page = await browser.newPage();
      page.setDefaultTimeout(60_000);
      const errors: string[] = [];
      page.on("pageerror", (error) => errors.push(error.message));
      // A launch link carries a single-use code, never the token.
      const launch = await fetch(`${url}/launch`, { method: "POST", headers: { Authorization: `Bearer ${token}` } });
      const { code } = (await launch.json()) as { code: string };
      await page.goto(`${url}/#code=${code}`);
      await page.getByRole("button", { name: "Open a model", exact: true }).waitFor();
      expect(new URL(page.url()).hash).toBe("");
      const logos = page.locator("img");
      await logos.first().waitFor();
      const widths = await logos.evaluateAll((images) =>
        Promise.all(
          images.map(async (image) => {
            await (image as HTMLImageElement).decode().catch(() => {});
            return (image as HTMLImageElement).naturalWidth;
          }),
        ),
      );
      expect(widths.length).toBeGreaterThan(0);
      expect(widths).not.toContain(0);
      const spent = await fetch(`${url}/token`, { method: "POST", body: JSON.stringify({ code }) });
      expect(spent.status).toBe(401);
      // A reload connects with the token the page kept.
      await page.reload();
      await page.getByRole("button", { name: "Open a model", exact: true }).waitFor();

      expect(cli("session", "open", model)).toContain("session 1");
      const listed = page.locator("[data-catchlight-session]").filter({ hasText: "blend_modes" });
      await listed.waitFor();
      if ((await page.locator("[data-catchlight-session][data-current]").count()) === 0) {
        await listed.click();
      }
      await page.locator("[data-catchlight-session][data-current]").filter({ hasText: "blend_modes" }).waitFor();

      cli("node", "set", "node-2", "--name", "Renamed by agent");
      await page.getByText("Renamed by agent").first().waitFor();

      // A version the agent saves is listed in the tab and opens read-only.
      expect(cli("version", "save", "-l", "agent pass")).toContain('saved version 1 "agent pass"');
      await page.locator("[data-catchlight-version-trigger]").click();
      await page.locator('[data-catchlight-version-option="1"]').filter({ hasText: "agent pass" }).click();
      await page.locator("[data-catchlight-version-banner]").filter({ hasText: "Viewing v1 · agent pass" }).waitFor();
      expect(cli("session", "list")).toContain("read-only: version 1 of session 1");
      await page.getByRole("button", { name: "Back to current" }).click();
      await page.locator("[data-catchlight-version-banner]").waitFor({ state: "detached" });

      // A second launch finds the first instead of starting another.
      const again = Bun.spawnSync([exe, "--no-open"], { env, stderr: "pipe" });
      expect(again.exitCode).toBe(0);
      expect(again.stderr.toString()).toContain("already running");
      expect(errors).toEqual([]);
    } finally {
      await browser.close();
      server.kill("SIGINT");
      await server.exited;
    }
    // Ctrl-C takes the connection file with it.
    expect(existsSync(connection)).toBe(false);
  },
  120_000,
);

const format5 = join(root, "tests/models/legacy/format5_spines.clm");

/** What opening `format5` warns, one per kind of change. */
const FORMAT5_WARNINGS = [
  'Removed 4 spines, "Body" (body), "Arm" (arm), "Tail" (tail) and 1 more: this version of Catchlight has no spine nodes.',
  'The art beneath 3 spines, "Body" (body), "Arm" (arm) and "Head" (head), no longer bends. The 3 nodes directly beneath them moved up, each to its nearest ancestor that remains.',
  'Dropped 1 binding on spine "Body" (body); its params stay in the model.',
];

test.skipIf(!browserExe || !existsSync(exe))(
  "a format-5 model the launcher opened shows its warnings once in the tab",
  async () => {
    const dir = await mkdtemp(join(tmpdir(), "catchlight-launcher-format5-"));
    const connection = join(dir, "connection.json");
    const env = {
      ...process.env,
      CATCHLIGHT_EDITOR_CONNECTION: connection,
      XDG_RUNTIME_DIR: dir,
      XDG_CACHE_HOME: join(dir, "cache"),
      CATCHLIGHT_KEEP: join(dir, "kept"),
    };
    const server = Bun.spawn([exe, "--no-open", "--port", "0", format5], { env, stderr: "pipe" });
    const browser = await chromium.launch({
      executablePath: browserExe!,
      headless: true,
      args: ["--no-sandbox", "--disable-dev-shm-usage", "--disable-gpu"],
    });
    try {
      const deadline = Date.now() + 30_000;
      while (!existsSync(connection)) {
        if (Date.now() > deadline) throw new Error("the launcher never wrote its connection file");
        await Bun.sleep(50);
      }
      const { url, token } = JSON.parse(await readFile(connection, "utf8")) as { url: string; token: string };
      const launch = await fetch(`${url}/launch`, { method: "POST", headers: { Authorization: `Bearer ${token}` } });
      const { code } = (await launch.json()) as { code: string };
      const page = await browser.newPage();
      page.setDefaultTimeout(60_000);
      await page.goto(`${url}/#code=${code}`);

      await page.locator("[data-catchlight-session][data-current]").filter({ hasText: "format5_spines" }).waitFor();
      const notice = page.locator("[data-catchlight-notice]");
      await notice.waitFor();
      expect(await page.locator("[data-catchlight-toast]").count()).toBe(1);
      expect((await notice.textContent())?.trim()).toBe(`${FORMAT5_WARNINGS[0]} (2 more in the Model tab.)`);
      for (const node of ["torso", "hand", "face"]) {
        await page.locator(`[data-catchlight-node][data-node="${node}"]`).first().waitFor();
      }
      expect(await page.locator('[data-catchlight-node][data-node="body"]').count()).toBe(0);

      await page.getByRole("button", { name: "Arrange", exact: true }).click();
      await page.locator('[data-catchlight-panel="right"] [data-catchlight-panel-tabs] > button', { hasText: "Model" }).click();
      const rows = page.locator('[data-catchlight-panel="right"] [data-catchlight-warning]');
      await rows.first().waitFor();
      expect(await rows.evaluateAll((all) => all.map((row) => row.textContent?.trim()))).toEqual(FORMAT5_WARNINGS);

      // A reload is a new page: it tells the user once more, then no more.
      await page.reload();
      await notice.waitFor();
      expect(await page.locator("[data-catchlight-toast]").count()).toBe(1);
    } finally {
      await browser.close();
      server.kill("SIGINT");
      await server.exited;
    }
    const said = await new Response(server.stderr).text();
    expect(said.split("\n").filter((line) => line.startsWith("warning: ")).map((line) => line.slice(9))).toEqual(FORMAT5_WARNINGS);
  },
  120_000,
);
