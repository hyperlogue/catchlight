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
      __CATCHLIGHT_EXAMPLE__: JSON.stringify(local?.example ?? null),
    },
    plugins: [react(), ...(local ? [local.plugin] : [])],
    server: {
      ...(local ? { host: "127.0.0.1" } : {}),
      fs: { allow: [workspaceRoot] },
    },
    build: {
      chunkSizeWarningLimit: 8192,
      rolldownOptions: {
        output: {
          // Other sites download Lan from here, so its address must outlive a
          // change to the file: no content hash in the name.
          assetFileNames: ({ names }: { names: string[] }) => names.includes("lan.clm") ? "models/lan.clm" : "assets/[name]-[hash][extname]",
        },
      },
    },
  };
});
