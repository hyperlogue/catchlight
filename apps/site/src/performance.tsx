import { Player } from "@catchlight/player";
import init, * as wasm from "@catchlight/wasm/player.js";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { lan, loadExample } from "./examples.js";
import { FaceDemo } from "./face-demo.js";
import { LipSyncDemo } from "./lipsync-demo.js";
import { openScene } from "./scene-demo.js";

async function openCharacter(mode: "face" | "lipsync", canvas: HTMLCanvasElement) {
  const player = await Player.create(wasm, canvas, await loadExample(lan));
  return {
    player,
    title: mode === "face" ? "Face tracking" : "Lip sync",
    view: mode === "face" ? <FaceDemo player={player} canvas={canvas} /> : <LipSyncDemo player={player} canvas={canvas} />,
  };
}

export async function start(mode: "face" | "lipsync" | "scene"): Promise<void> {
  const host = document.getElementById("editor");
  if (!host) throw new Error("index.html has no #editor to mount into");
  await init();
  // WebGL2 owns its first canvas. Keep it across React's StrictMode remount.
  const canvas = document.createElement("canvas");
  const { player, title, view } = await (mode === "scene" ? openScene(canvas) : openCharacter(mode, canvas));
  const root = createRoot(host);
  root.render(
    <StrictMode>
      <div className="demo-shell">
        <nav className="demo-nav"><a href={import.meta.env.BASE_URL}>← Catchlight</a><span>{title}</span>
          <a className="repo-link" href="https://github.com/hyperlogue/catchlight">GitHub ↗</a></nav>
        {view}
      </div>
    </StrictMode>,
  );
  if (new URLSearchParams(location.search).has("probe")) {
    (globalThis as unknown as Record<string, unknown>).__catchlightProbe = { player };
  }
  window.addEventListener("pagehide", event => {
    if (event.persisted) return;
    root.unmount();
    player.dispose();
  });
}
