import { Player } from "@catchlight/player";
import * as wasm from "@catchlight/wasm/player.js";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { lan, loadExample } from "./examples.js";
import { FaceDemo } from "./face-demo.js";
import { LipSyncDemo } from "./lipsync-demo.js";

export async function start(mode: "face" | "lipsync"): Promise<void> {
  const host = document.getElementById("editor");
  if (!host) throw new Error("index.html has no #editor to mount into");
  const bytes = await loadExample(lan);
  // WebGL2 owns its first canvas. Keep it across React's StrictMode remount.
  const canvas = document.createElement("canvas");
  const player = await Player.create(wasm, canvas, bytes);
  const root = createRoot(host);
  root.render(
    <StrictMode>
      <div className="demo-shell">
        <nav className="demo-nav"><a href={import.meta.env.BASE_URL}>← Catchlight</a><span>{mode === "face" ? "Face tracking" : "Lip sync"}</span>
          <a className="repo-link" href="https://github.com/hyperlogue/catchlight">GitHub ↗</a></nav>
        {mode === "face" ? <FaceDemo player={player} canvas={canvas} /> : <LipSyncDemo player={player} canvas={canvas} />}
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
