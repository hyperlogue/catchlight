import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const executablePath = process.env.CHROMIUM ?? Bun.which("chromium");

/** Runs in the page: every conformance case against the browser's own IndexedDB. */
const ENTRY = `
import { IndexedDbProjectStore, LockedError, ReadOnlyError, runConformance } from "@catchlight/editor-core";
import cases from "${fileURLToPath(new URL("../../../crates/catchlight-project/src/conformance/cases.json", import.meta.url))}";

let made = 0;
globalThis.conformance = () => runConformance({
  create: () => IndexedDbProjectStore.open("conformance-" + made++),
  reopen: (store) => {
    store.close();
    return IndexedDbProjectStore.open(store.name);
  },
}, cases);

// With the browser's own locks: what one page's handles do to each other.
globalThis.locking = async () => {
  const said = [];
  const refused = async (what, error, doing) => {
    try {
      await doing();
      said.push(what + ": not refused");
    } catch (thrown) {
      if (!(thrown instanceof error)) said.push(what + ": " + thrown);
    }
  };
  const writer = await IndexedDbProjectStore.open("locking");
  await writer.commit(0, []);
  await refused("a second writer", LockedError, () => IndexedDbProjectStore.open("locking"));
  const reader = await IndexedDbProjectStore.open("locking", { mode: "read" });
  await refused("a reader's commit", ReadOnlyError, () => reader.commit(1, []));
  const thief = await IndexedDbProjectStore.open("locking", { mode: "steal" });
  await thief.commit(1, []);
  await refused("the robbed writer's commit", ReadOnlyError, () => writer.commit(2, []));
  thief.close();
  const next = await IndexedDbProjectStore.open("locking");
  if ((await next.read([])).revision !== 2) said.push("the revision is not 2");
  return said;
};
`;

test.skipIf(!executablePath)("IndexedDbProjectStore conforms and locks in a real browser", async () => {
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
    const locking = await page.evaluate(() => (globalThis as unknown as { locking(): Promise<string[]> }).locking());
    expect(locking).toEqual([]);
    expect(errors).toEqual([]);
  } finally {
    await browser.close();
    await server.stop(true);
  }
}, 120000);
