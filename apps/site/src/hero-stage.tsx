/** The homepage's live character: Lan in `@catchlight/player`, started after the first paint. */
import type { FrameOptions, HitTester, LipSync, Player } from "@catchlight/player";
import { useEffect, useRef, useState } from "react";
import poster from "../../../assets/home-poster.webp";
import { lan } from "./examples.js";
import { downloadModel } from "./loading.js";
import en from "./voices/en.m4a?url";
import ja from "./voices/ja.m4a?url";
import zh from "./voices/zh.m4a?url";

/** Head and shoulders; the poster is drawn with the same frame. */
const BUST: FrameOptions = { padding: 0.32, offset: [0, -6] };

const VOICES = [
  { id: "en", label: "English", url: en },
  { id: "zh", label: "中文", url: zh },
  { id: "ja", label: "日本語", url: ja },
] as const;

const TIER: Record<string, string> = { webgpu: "WebGPU", webgl2: "WebGL2" };

/** A visitor who asked for less data or less motion starts Lan themselves. */
function startsUnasked(): boolean {
  const connection = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection;
  return !connection?.saveData && !matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function HeroStage() {
  const host = useRef<HTMLDivElement>(null);
  const audio = useRef<HTMLAudioElement>(null);
  const [awake, setAwake] = useState(startsUnasked);
  const [progress, setProgress] = useState<number>();
  const [player, setPlayer] = useState<Player>();
  const [failed, setFailed] = useState(false);
  const [shown, setShown] = useState<string>();
  const [speaking, setSpeaking] = useState<string>();
  const [touched, setTouched] = useState(false);
  const sync = useRef<Promise<LipSync>>(undefined);

  useEffect(() => {
    if (!awake) return;
    let disposed = false;
    let made: Player | undefined;
    const canvas = document.createElement("canvas");
    canvas.setAttribute("aria-label", "Lan, an interactive Catchlight character who follows your cursor");
    const url = new URL(lan.file, new URL(import.meta.env.BASE_URL, location.href)).href;
    Promise.all([
      import("@catchlight/player"),
      import("@catchlight/wasm/player.js"),
      downloadModel(url, lan.name, lan.size, (_label, _detail, fraction) => setProgress(fraction)),
    ]).then(async ([{ Player }, wasm, bytes]) => {
      if (disposed) return;
      const created = await Player.create(wasm, canvas, bytes, { background: "transparent" });
      if (disposed) { created.dispose(); return; }
      made = created;
      created.frame("head", BUST);
      created.setBlinking(true);
      host.current!.append(canvas);
      setPlayer(created);
    }).catch(cause => {
      if (disposed) return;
      console.error(cause);
      setFailed(true);
    });
    return () => {
      disposed = true;
      void sync.current?.then(heard => heard.stop(), () => {});
      made?.dispose();
      canvas.remove();
    };
  }, [awake]);

  useEffect(() => {
    if (!player) return;
    const canvas = host.current!.querySelector("canvas")!;
    const controller = new AbortController();
    const { signal } = controller;

    // Each idle clip ends at rest, so the next can start where it stopped.
    const idles = player.clips().filter(clip => clip.startsWith("idle"));
    let next = 0;
    const idle = setInterval(() => {
      if (idles.length && !player.playing()) player.play(idles[next++ % idles.length]!);
    }, 250);
    const greeting = setTimeout(() => player.express("happy", { hold: 2 }), 900);

    const look = (event: PointerEvent) => {
      const box = canvas.getBoundingClientRect();
      player.lookAt(event.clientX - box.left, event.clientY - box.top);
    };
    window.addEventListener("pointermove", look, { signal });
    // A finger lifts without leaving, so a touch ends the look as a mouse leaving does.
    window.addEventListener("pointerup", event => { if (event.pointerType !== "mouse") player.lookAt(); }, { signal });
    document.documentElement.addEventListener("pointerleave", () => player.lookAt(), { signal });

    let tester: Promise<HitTester> | undefined;
    canvas.addEventListener("click", event => {
      tester ??= player.hitTester({ detail: 4 });
      void tester.then(hits => {
        const touch = hits.touch(event.offsetX, event.offsetY);
        if (!touch) return;
        setTouched(true);
        setShown(undefined);
        // Hair lies over the face and is outside the head zone, so any part under the point counts.
        const head = touch.parts.some(part => part.zones.includes("head"));
        player.express(head ? "happy" : "surprised", { hold: 1.6 });
      }, () => {});
    }, { signal });

    let seen = true;
    const rest = () => { if (seen && !document.hidden) player.resume(); else player.pause(); };
    const watcher = new IntersectionObserver(([entry]) => { seen = entry!.isIntersecting; rest(); });
    watcher.observe(canvas);
    document.addEventListener("visibilitychange", rest, { signal });

    return () => {
      controller.abort();
      watcher.disconnect();
      clearInterval(idle);
      clearTimeout(greeting);
    };
  }, [player]);

  const express = (name: string) => {
    if (!player) return;
    const on = shown === name ? undefined : name;
    player.express(on);
    setShown(on);
    setTouched(true);
  };

  const speak = (voice: (typeof VOICES)[number]) => {
    const element = audio.current;
    if (!player || !element) return;
    setTouched(true);
    if (speaking === voice.id) {
      element.pause();
      setSpeaking(undefined);
      return;
    }
    element.src = voice.url;
    sync.current ??= import("@catchlight/player")
      .then(({ startLipSync }) => startLipSync(player, element, { delaySound: true }));
    sync.current.then(() => element.play()).then(() => setSpeaking(voice.id), cause => {
      console.error(cause);
      setSpeaking(undefined);
    });
  };

  const loading = awake && !player && !failed;
  return (
    <div className="home-stage" data-live={player ? "" : undefined}>
      <div className="home-stage-view" ref={host}>
        <img className="home-stage-poster" src={poster} alt={player ? "" : "Lan, a Catchlight character"}
          width="880" height="1000" />
        {player && <span className="home-stage-tier">Live · {TIER[player.gpuTier] ?? player.gpuTier}</span>}
        {player && !touched && <span className="home-stage-hint">Move your cursor or tap Lan</span>}
        {loading && (
          <span className="home-stage-loading" role="status">
            Loading Lan{progress === undefined ? "…" : ` · ${Math.floor(progress * 100)}%`}
          </span>
        )}
        {!awake && (
          <button type="button" className="home-stage-wake" onClick={() => setAwake(true)}>
            Start live demo <small>{(lan.size! / 1048576).toFixed(0)} MB</small>
          </button>
        )}
        {failed && (
          <span className="home-stage-loading" role="alert">
            Your browser needs WebGPU or WebGL2 to animate Lan.
          </span>
        )}
      </div>
      <div className="home-stage-controls">
        <div className="home-stage-row" role="group" aria-label="Expression">
          <span className="home-stage-label">Mood</span>
          {(player?.expressions() ?? ["happy", "angry", "sad", "relaxed", "surprised"]).map(name => (
            <button type="button" key={name} disabled={!player} aria-pressed={shown === name}
              onClick={() => express(name)}>{name}</button>
          ))}
        </div>
        <div className="home-stage-row" role="group" aria-label="Voice">
          <span className="home-stage-label">Voice</span>
          {VOICES.map(voice => (
            <button type="button" key={voice.id} disabled={!player} aria-pressed={speaking === voice.id}
              onClick={() => speak(voice)}>{voice.label}</button>
          ))}
        </div>
        <audio ref={audio} preload="none" onEnded={() => setSpeaking(undefined)} />
        <p className="home-stage-more">
          <a href="?demo=face">Try face tracking <span aria-hidden="true">↗</span></a>
          <a href="?demo=editor">Inspect in the editor <span aria-hidden="true">↗</span></a>
        </p>
      </div>
    </div>
  );
}
