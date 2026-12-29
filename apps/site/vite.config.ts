import { stat } from "node:fs/promises";
import { fileURLToPath } from "node:url";

import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { localExample } from "./local-example.js";

const workspaceRoot = fileURLToPath(new URL("../..", import.meta.url));

export default defineConfig(async ({ command, isPreview }) => {
  const path = command === "serve" && !isPreview
    ? process.env.CATCHLIGHT_LOCAL_MODEL
    : undefined;
  const local = path ? await localExample(path) : undefined;
  return {
    // GitHub Pages serves under /<repo>/; a dev server and `preview` serve under /.
    base: process.env.VITE_BASE ?? "/",
    define: {
      // Fetch exposes decoded bytes; HTTP Content-Length may describe compression.
      __CATCHLIGHT_LAN_SIZE__: (await stat(new URL("../../assets/characters/lan.clm", import.meta.url))).size,
      __CATCHLIGHT_LAN_HERO_SIZE__: (await stat(new URL("../../assets/characters/lan-hero.clm", import.meta.url))).size,
      __CATCHLIGHT_CAFE_SIZE__: (await stat(new URL("../../assets/scenes/cafe.clm", import.meta.url))).size,
      __CATCHLIGHT_EXAMPLE__: JSON.stringify(local?.example ?? null),
    },
    plugins: [react(), ...(local ? [local.plugin] : [])],
    server: {
      ...(local ? { host: "127.0.0.1" } : {}),
      fs: { allow: [workspaceRoot] },
    },
    build: {
      chunkSizeWarningLimit: 8192,
      // Vite's default list, but with Safari 15, which the player supports too. For the
      // default 16.4, `max-width` queries come out as `width<=`, which older Safari ignores.
      cssTarget: ["chrome111", "edge111", "firefox114", "safari15", "ios15"],
      rolldownOptions: {
        output: {
          // Keep the models addressable by filename in downloaded scene recipes.
          assetFileNames: ({ names }: { names: string[] }) =>
            names.includes("lan.clm") || names.includes("cafe.clm") ? "models/[name][extname]" : "assets/[name]-[hash][extname]",
        },
      },
    },
  };
});
