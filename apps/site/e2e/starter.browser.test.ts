import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { createServer } from "vite";
import siteConfig from "../vite.config.js";

const executablePath = process.env.CHROMIUM ?? Bun.which("chromium");

test.skipIf(!executablePath)("the demo preloads its sample and reopens it from the empty state", async () => {
  const previous = process.env.CATCHLIGHT_LOCAL_MODEL;
  let config;
  try {
    delete process.env.CATCHLIGHT_LOCAL_MODEL;
    config = await siteConfig({ command: "serve", mode: "test", isPreview: false });
  } finally {
    if (previous !== undefined) process.env.CATCHLIGHT_LOCAL_MODEL = previous;
  }
  const server = await createServer({
    ...config,
    root: fileURLToPath(new URL("..", import.meta.url)),
    configFile: false,
    envDir: false,
    logLevel: "silent",
    server: { ...config.server, host: "127.0.0.1", port: 0, hmr: false },
  });
  await server.listen();
  const browser = await chromium.launch({
    executablePath: executablePath!, headless: true,
    args: ["--no-sandbox", "--disable-dev-shm-usage", "--disable-gpu"],
  });
  try {
    // The homepage's live character starts unasked only where motion is welcome; here it would
    // fetch a model of its own.
    const page = await browser.newPage({ reducedMotion: "reduce" });
    page.setDefaultTimeout(60000);
    const models: string[] = [], errors: string[] = [];
    const wasmFiles = () => page.evaluate(() => [...new Set(performance.getEntriesByType("resource")
      .map(entry => new URL(entry.name).pathname.split("/").pop())
      .filter(name => name?.endsWith(".wasm")))]);
    page.on("request", request => { if (request.resourceType() === "fetch" && new URL(request.url()).pathname.endsWith(".clm")) models.push(request.url()); });
    page.on("pageerror", error => errors.push(error.message));
    await page.goto(server.resolvedUrls!.local[0]!, { waitUntil: "networkidle" });
    await page.getByRole("heading", { name: "Bring a character to life." }).waitFor();
    expect(models).toHaveLength(0);
    expect(await wasmFiles()).toEqual([]);
    await page.getByRole("link", { name: /Watch the session/ }).click();
    const current = page.locator("[data-catchlight-session][data-current]");
    await current.waitFor();
    expect(await current.textContent()).toContain("Sample");
    expect(await wasmFiles()).toEqual(["catchlight_bg.wasm"]);
    expect(models).toHaveLength(1);
    await current.locator("[data-catchlight-session-close]").click();
    await page.getByRole("button", { name: "Create a model", exact: true }).waitFor();
    expect(await page.getByRole("button", { name: "Open a model", exact: true }).isVisible()).toBe(true);
    await page.getByRole("button", { name: "Open starter model" }).click();
    await current.waitFor();
    expect(await current.textContent()).toContain("Sample");
    expect(models).toHaveLength(2);
    expect(models[1]).toBe(models[0]);
    expect(errors).toEqual([]);
    await page.getByRole("link", { name: "← Catchlight" }).click();
    await page.locator('a.home-demo[href="?demo=face"]').click();
    await page.getByRole("button", { name: "Start camera" }).waitFor();
    expect(await wasmFiles()).toEqual([expect.stringMatching(/^player_(simd_)?bg\.wasm$/)]);
    expect(await page.locator("video").evaluate(video => (video as HTMLVideoElement).srcObject)).toBeNull();
    await page.getByRole("button", { name: "Start camera" }).click();
    await page.getByRole("status").filter({ hasText: "Tracking stopped" }).waitFor();
    expect(await page.getByRole("button", { name: "Start camera" }).isVisible()).toBe(true);
    await page.route(/@mediapipe_tasks-vision.*\.js/, route => route.fulfill({
      contentType: "application/javascript",
      body: `export const FilesetResolver = { forVisionTasks: async () => ({}) };
        const s = Math.sin(0.2), c = Math.cos(0.2);
        // By columns, x toward the image's right: a head turned and tilted toward the subject's left.
        const head = [c * c, -s * c, -s, 0, s, c, 0, 0, c * s, -s * s, c, 0, 0, 0, -50, 1];
        export const FaceLandmarker = { createFromOptions: async () => ({
          close() { globalThis.detectorClosed = true; },
          detectForVideo() { return { faceLandmarks: [[]], facialTransformationMatrixes: [{ rows: 4, columns: 4, data: head }],
            faceBlendshapes: [{ categories: [
              { categoryName: "eyeBlinkLeft", score: 1 },
              { categoryName: "jawOpen", score: 0.5 }
            ] }] }; }
        }) };
        const point = (x, y, z) => ({ x, y, z, visibility: 1 });
        const shoulders = (left, right) => [...Array(11).fill(point(0, 0, 0)), left, right];
        export const PoseLandmarker = { createFromOptions: async () => {
          if (globalThis.failPose) throw new Error("pose unavailable");
          return {
          close() { globalThis.poserClosed = true; },
          // Shoulders turned and leaning toward the subject's left: that one is further away and lower.
          detectForVideo() { return { landmarks: [shoulders(point(0.7, 0.5, 0), point(0.5, 0.5, 0))],
            worldLandmarks: [shoulders(point(0.1, 0.05, 0.1), point(-0.1, 0, 0))] }; }
        }; } };`,
    }));
    await page.goto(`${server.resolvedUrls!.local[0]}?demo=face&probe=1`);
    await page.getByRole("button", { name: "Start camera" }).waitFor();
    await page.evaluate(() => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 32;
      const context = canvas.getContext("2d")!;
      // A canvas stream only emits frames when the canvas changes.
      let shade = 0;
      setInterval(() => { context.fillStyle = `rgb(${shade = (shade + 1) % 256}, 0, 0)`; context.fillRect(0, 0, 32, 32); }, 33);
      const state = globalThis as unknown as { testStream: MediaStream; failPose: boolean };
      state.failPose = true;
      Object.defineProperty(navigator.mediaDevices, "getUserMedia", { value: async () => {
        state.testStream = canvas.captureStream(30);
        return state.testStream;
      } });
    });
    await page.getByRole("button", { name: "Start camera" }).click();
    await page.getByRole("status").filter({ hasText: "Tracking stopped" }).waitFor();
    expect(await page.evaluate(() => {
      const state = globalThis as unknown as { testStream: MediaStream; failPose: boolean; detectorClosed: boolean };
      state.failPose = false;
      const closed = state.detectorClosed && state.testStream.getTracks().every(t => t.readyState === "ended");
      state.detectorClosed = false;
      return closed;
    })).toBe(true);
    await page.getByRole("button", { name: "Start camera" }).click();
    await page.getByRole("status").filter({ hasText: "Tracking live" }).waitFor();
    const readPose = () => page.evaluate(() => {
      const { player } = (globalThis as unknown as { __catchlightProbe: { player: import("@catchlight/player").Player } }).__catchlightProbe;
      return player.params().filter(p => ["eye_left_open", "eye_right_open", "mouth_open", "head_yaw", "head_roll", "body_yaw", "body_roll"].includes(p.name))
        .map(p => ({ name: p.name, value: player.paramValue(p.id), default: p.default }));
    });
    // Whether head and torso both go toward the left of the screen, or both toward its right. Her
    // yaw params are positive toward her left, and her roll params toward her right.
    const goes = (side: "left" | "right") => async () => {
      const values = new Map((await readPose()).map(p => [p.name, p.value ?? 0]));
      return [["head_yaw", -1], ["body_yaw", -1], ["head_roll", 1], ["body_roll", 1]].every(([name, left]) =>
        values.get(name as string)! * (left as number) * (side === "left" ? 1 : -1) > 5);
    };
    const reaches = async (there: () => Promise<boolean>) => {
      for (let tries = 0; tries < 100 && !(await there()); tries++) await page.waitForTimeout(100);
      return there();
    };
    // Mirrored by default: the tracked left eye closes the eye on that side of the screen.
    let pose = await readPose();
    expect(pose.find(p => p.name === "eye_right_open")?.value).toBe(0);
    expect(pose.find(p => p.name === "mouth_open")?.value).toBe(0.75);
    // The torso eases toward the tracked shoulder turn and stops at the rig's limit.
    const bodyYaw = async () => (await readPose()).find(p => p.name === "body_yaw")?.value;
    for (let tries = 0; tries < 100 && (await bodyYaw()) !== -7.5; tries++) await page.waitForTimeout(100);
    expect(await bodyYaw()).toBe(-7.5);
    expect(await reaches(goes("left"))).toBe(true);
    await page.getByRole("switch", { name: "Mirror left and right" }).uncheck();
    await page.waitForFunction(() => !document.querySelector("video")!.classList.contains("mirrored"));
    for (let tries = 0; tries < 100 && (await readPose()).find(p => p.name === "eye_left_open")?.value !== 0; tries++)
      await page.waitForTimeout(100);
    pose = await readPose();
    expect(pose.find(p => p.name === "eye_left_open")?.value).toBe(0);
    for (let tries = 0; tries < 100 && (await bodyYaw()) !== 7.5; tries++) await page.waitForTimeout(100);
    expect(await bodyYaw()).toBe(7.5);
    expect(await reaches(goes("right"))).toBe(true);
    await page.getByRole("switch", { name: "Stats for nerds" }).check();
    const stats = page.getByRole("region", { name: "Stats for nerds" });
    await stats.getByText("mouth_open").waitFor();
    expect(await stats.getByText(/nodes ·/).textContent()).toMatch(/[1-9]\d* nodes · [1-9]\d* params · [1-9]\d* textures/);
    expect(await page.locator(".tier-badge").textContent()).toMatch(/^WebGPU$|^WebGL2$/);
    await page.getByRole("button", { name: "Stop camera" }).click();
    expect(await page.evaluate(() => {
      const state = globalThis as unknown as { testStream: MediaStream; detectorClosed: boolean; poserClosed: boolean };
      return state.detectorClosed && state.poserClosed && state.testStream.getTracks().every(t => t.readyState === "ended");
    })).toBe(true);
    for (const param of await readPose()) expect(param.value).toBe(param.default);
    await page.getByRole("link", { name: "← Catchlight" }).click();
    await page.getByRole("heading", { name: "Bring a character to life." }).waitFor();
    await page.getByRole("link", { name: /Try lip sync/ }).click();
    await page.getByRole("heading", { name: /Any voice/ }).waitFor();
    expect(await wasmFiles()).toEqual([expect.stringMatching(/^player_(simd_)?bg\.wasm$/)]);
    expect(errors).toEqual([]);
  } finally {
    await browser.close();
    await server.close();
  }
}, 90000);
