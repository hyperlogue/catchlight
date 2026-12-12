import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const executablePath = process.env.CHROMIUM ?? Bun.which("chromium");

/** Runs in the page: every conformance case against the browser's own IndexedDB. */
const ENTRY = `
import { IndexedDbProjectStore, runConformance } from "@catchlight/editor-core";
import cases from "${fileURLToPath(new URL("../../../crates/catchlight-project/src/conformance/cases.json", import.meta.url))}";

let made = 0;
globalThis.conformance = () => runConformance({
  create: () => IndexedDbProjectStore.open("conformance-" + made++),
  reopen: (store) => {
    store.close();
    return IndexedDbProjectStore.open(store.name);
  },
}, cases);
`;

test.skipIf(!executablePath)("IndexedDbProjectStore conforms in a real browser", async () => {
  const entry = fileURLToPath(new URL("./project-store.entry.gen.ts", import.meta.url));
  await Bun.write(entry, ENTRY);
  let script: string;
  try {
    const built = await Bun.build({ entrypoints: [entry], target: "browser", format: "esm" });
    expect(built.logs.filter((log) => log.level === "error")).toEqual([]);
    script = await built.outputs[0]!.text();
  } finally {
    await Bun.file(entry).delete();
  }
  // Served, because a page without an origin has no IndexedDB.
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: (request) => {
      const html = new URL(request.url).pathname === "/";
      return new Response(html ? `<script type="module" src="/run.js"></script>` : script, {
        headers: { "content-type": html ? "text/html" : "text/javascript" },
      });
    },
  });
  const browser = await chromium.launch({
    executablePath: executablePath!, headless: true,
    args: ["--no-sandbox", "--disable-dev-shm-usage", "--disable-gpu"],
  });
  try {
    const page = await browser.newPage();
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(`http://127.0.0.1:${server.port}/`);
    await page.waitForFunction(() => "conformance" in globalThis);
    const failures = await page.evaluate(() => (globalThis as unknown as { conformance(): Promise<string[]> }).conformance());
    expect(failures).toEqual([]);
    expect(errors).toEqual([]);
  } finally {
    await browser.close();
    await server.stop(true);
  }
}, 120000);
