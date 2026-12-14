import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join, resolve } from "node:path";

const engine = "tyranoscript_v603b";
const root = import.meta.dir;

export async function prepare(directory: string) {
  const archive = resolve(process.env.TYRANO_ZIP || join(root, "dist", engine + ".zip"));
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
  const extract = (file: string, dest: string) => execFileSync("python3", ["-m", "zipfile", "-e", file, dest]);
  mkdirSync(directory, { recursive: true });
  extract(archive, directory);
  extract(join(root, "dist/catchlight.tbp"), join(game, "data/others/plugin"));
  copyFileSync(join(root, "examples/first.ks"), join(game, "data/scenario/first.ks"));
  copyFileSync(join(root, "../../assets/characters/lan-hero.clm"), join(game, "data/others/lan-hero.clm"));
  // The first sentence of each site sample, cut in the silence before the
  // next. PCM also works in desktop builds without an AAC decoder.
  for (const [language, duration] of [["en", "3.6"], ["ja", "3.9"], ["zh", "3.2"]] as const) {
    execFileSync("ffmpeg", [
      "-v", "error", "-y", "-i", join(root, "../../apps/site/src/voices", language + ".m4a"),
      "-t", duration, "-ar", "24000", join(game, "data/sound", language + ".wav"),
    ]);
  }
  return game;
}

export function serve(game: string) {
  return Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      const path = new URL(request.url).pathname;
      if (path === "/favicon.ico") return new Response(null, { status: 204 });
      const file = Bun.file(join(game, path === "/" ? "index.html" : path));
      return await file.exists() ? new Response(file) : new Response(null, { status: 404 });
    },
  });
}

if (import.meta.main) {
  const game = await prepare(join(root, "dist/demo"));
  console.log("Open " + serve(game).url.href);
}
