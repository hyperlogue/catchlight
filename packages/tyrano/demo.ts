import { execFileSync } from "node:child_process";
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const engine = "tyranoscript_v603b";
const root = import.meta.dir;
const dist = join(root, "dist");
const model = "lan-hero.clm";
const zip = (cwd: string, file: string, entry: string) =>
  execFileSync("python3", ["-m", "zipfile", "-c", join(dist, file), entry], { cwd });
const extract = (file: string, dest: string) => execFileSync("python3", ["-m", "zipfile", "-e", file, dest]);

function assets(game: string) {
  execFileSync("cargo", ["xtask", "tyrano-model"], { cwd: root, stdio: "inherit" });
  zip(dist, "lan-hero.zip", model);
  // Keep the downloads separate from the third-party engine and its sample game.
  const stage = mkdtempSync(join(dist, "assets-"));
  try {
    const data = join(stage, "data");
    for (const folder of ["scenario", "others/plugin", "sound"]) mkdirSync(join(data, folder), { recursive: true });
    extract(join(dist, "catchlight.tbp"), join(data, "others/plugin"));
    copyFileSync(join(root, "examples/first.ks"), join(data, "scenario/first.ks"));
    copyFileSync(join(dist, model), join(data, "others", model));
    // Cut the first sentence from each site sample, ending in the silence before the next.
    for (const [language, duration] of [["en", "3.6"], ["ja", "3.9"], ["zh", "3.2"]] as const) {
      execFileSync("ffmpeg", [
        "-v", "error", "-i", join(root, "../../apps/site/src/voices", language + ".m4a"),
        "-t", duration, "-ar", "24000", "-b:a", "64k", join(data, "sound", language + ".mp3"),
      ]);
    }
    zip(stage, "tyrano-assets.zip", "data");
    cpSync(data, join(game, "data"), { recursive: true });
    const room = join(game, "data/bgimage/room.jpg");
    const smaller = join(stage, "room.jpg");
    execFileSync("ffmpeg", ["-v", "error", "-i", room, "-q:v", "3", smaller]);
    copyFileSync(smaller, room);
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}

export async function prepare(directory: string) {
  const archive = resolve(process.env.TYRANO_ZIP || join(dist, engine + ".zip"));
  if (!await Bun.file(archive).exists() && !process.env.TYRANO_ZIP) {
    const response = await fetch("https://tyrano.jp/download/studio/" + engine + ".zip");
    if (!response.ok) throw Error("Downloading TyranoScript: " + response.status);
    await Bun.write(archive, response);
  }
  const hash = new Bun.CryptoHasher("sha256").update(await Bun.file(archive).bytes()).digest("hex");
  if (hash !== "87b2bc79f9d14ad471a0d20f81ae4abf9db38892e581209fdddc0b1326ccff81") {
    throw Error("Expected the original TyranoScript 6.03b archive");
  }
  const game = join(directory, engine);
  mkdirSync(directory, { recursive: true });
  extract(archive, directory);
  assets(game);
  return game;
}

export function serve(game: string, port = 0) {
  const encoded = new Map<string, Uint8Array<ArrayBuffer>>();
  return Bun.serve({
    hostname: "127.0.0.1",
    port,
    async fetch(request) {
      const path = new URL(request.url).pathname;
      if (path === "/favicon.ico") return new Response(null, { status: 204 });
      if (path === "/lan-hero.zip" || path === "/tyrano-assets.zip") {
        return new Response(Bun.file(join(dist, path)), { headers: { "Content-Disposition": "attachment" } });
      }
      const name = path === "/" ? "index.html" : path;
      const file = Bun.file(join(game, name));
      if (!await file.exists()) return new Response(null, { status: 404 });
      if (!/\.(clm|wasm|js|css|html)$/i.test(name)) return new Response(file);

      const accept = request.headers.get("accept-encoding")?.toLowerCase().split(/,\s*/) ?? [];
      const encoding = accept.includes("br") ? "br" : accept.includes("gzip") ? "gzip" : undefined;
      const headers = new Headers({ "Vary": "Accept-Encoding", "Content-Type": file.type || "application/octet-stream" });
      if (path.endsWith(".clm")) headers.set("Cache-Control", "private, max-age=3600");
      if (!encoding || file.size < 1024) return new Response(file, { headers });
      const key = encoding + path;
      let payload = encoded.get(key);
      if (!payload) {
        const bytes = await file.bytes();
        payload = encoding === "br"
          ? brotliCompressSync(bytes, { params: { [constants.BROTLI_PARAM_QUALITY]: 6 } })
          : gzipSync(bytes);
        encoded.set(key, payload);
      }
      headers.set("Content-Encoding", encoding);
      return new Response(payload, { headers });
    },
  });
}

if (import.meta.main) {
  const game = await prepare(join(dist, "demo"));
  console.log("Open " + serve(game, Number(process.env.PORT || 0)).url.href);
}
