/** The homepage's live character: Lan in `@catchlight/player`, started after the first paint. */
import type { Camera, HitTester, LipSync, Player } from "@catchlight/player";
import { useEffect, useRef, useState } from "react";
import poster from "../../../assets/home-poster.webp";
import { lanHero as lan } from "./examples.js";
import { downloadModel } from "./loading.js";
import en from "./voices/en.m4a?url";
import ja from "./voices/ja.m4a?url";
import zh from "./voices/zh.m4a?url";

/** Head and shoulders, in world units; the poster is drawn with the same camera. */
const BUST: Camera = { center: [-2.8, 807.8], height: 484 };
/** Pulled back to the waist, where this Lan ends, so that the hair's springs show under the mesh. */
const PULLED: Camera = { center: [-2.8, 720], height: 701.6 };

const VOICES = [
  { id: "en", label: "English", url: en },
  { id: "zh", label: "中文", url: zh },
  { id: "ja", label: "日本語", url: ja },
] as const;

const TIER: Record<string, string> = { webgpu: "WebGPU", webgl2: "WebGL2" };

const MESH = "#2f95ee";
const SPRING = "#f2711c";
/** CSS pixels under which an edge is too short to read as a line; the eyelids' would paint the eyes solid. */
const FINE = 4;
/** How far Lan's head follows the cursor, against how far a head turns by itself. */
const HEAD_TURN = 1.5;

/** The bust's camera, pulled back by `amount` of the way to the mesh's. */
function pulledBack(amount: number): Camera {
  const eased = amount * amount * (3 - 2 * amount);
  const between = (from: number, to: number) => from + (to - from) * eased;
  return {
    center: [between(BUST.center[0], PULLED.center[0]), between(BUST.center[1], PULLED.center[1])],
    height: between(BUST.height, PULLED.height),
  };
}

/** Strokes the posed meshes and the motion response chains over the player's picture. */
function sketch(player: Player, pen: CanvasRenderingContext2D) {
  const edges = player.meshEdges();
  // None while the player is mid-frame: the last sketch stays.
  if (!edges.length) return;
  const { clientWidth: width, clientHeight: height } = pen.canvas;
  const scale = devicePixelRatio;
  if (pen.canvas.width !== Math.round(width * scale) || pen.canvas.height !== Math.round(height * scale)) {
    pen.canvas.width = Math.round(width * scale);
    pen.canvas.height = Math.round(height * scale);
  }
  pen.setTransform(scale, 0, 0, scale, 0, 0);
  pen.clearRect(0, 0, width, height);
  pen.strokeStyle = MESH;
  pen.lineWidth = 0.6;
  pen.globalAlpha = 0.5;
  pen.beginPath();
  for (let i = 0; i < edges.length; i += 4) {
    const [x0, y0, x1, y1] = [edges[i]!, edges[i + 1]!, edges[i + 2]!, edges[i + 3]!];
    if (Math.hypot(x1 - x0, y1 - y0) < FINE) continue;
    pen.moveTo(x0, y0);
    pen.lineTo(x1, y1);
  }
  pen.stroke();

  // A strand's chain is drawn through where each of its links starts to bend it, down to the
  // vertex the last one reads. A response on its own only lifts a strand, and is left out.
  const responses = player.motionResponses();
  const byId = new Map(responses.map(response => [response.id, response]));
  const held = new Set(responses.map(response => response.parent));
  const links = responses.filter(({ id, parent, anchor }) => anchor && (parent !== undefined || held.has(id)));
  pen.globalAlpha = 1;
  pen.strokeStyle = pen.fillStyle = SPRING;
  pen.lineWidth = 1.5;
  pen.beginPath();
  for (const { id, parent, origin, anchor } of links) {
    const above = parent !== undefined ? byId.get(parent)?.anchor : undefined;
    for (const end of [above, held.has(id) ? undefined : origin]) {
      if (!end) continue;
      pen.moveTo(end[0], end[1]);
      pen.lineTo(anchor![0], anchor![1]);
    }
  }
  pen.stroke();
  for (const { anchor, output } of links) {
    // A link swells with what it gives its param, of which even a wild swing is a part.
    pen.beginPath();
    pen.arc(anchor![0], anchor![1], 2.5 + 5 * Math.min(1, 4 * Math.abs(output)), 0, Math.PI * 2);
    pen.fill();
  }
}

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
  const [shown, setShown] = useState<string | undefined>("happy");
  const mood = useRef(shown);
  mood.current = shown;
  const [speaking, setSpeaking] = useState<string>();
  const [touched, setTouched] = useState(false);
  const [meshed, setMeshed] = useState(false);
  const sync = useRef<Promise<LipSync>>(undefined);
  const stage = useRef<HTMLCanvasElement>(undefined);
  const overlay = useRef<HTMLCanvasElement>(null);
  const resting = useRef(false);
  const pulled = useRef(0);

  useEffect(() => {
    if (!awake) return;
    let disposed = false;
    let made: Player | undefined;
    const canvas = document.createElement("canvas");
    canvas.setAttribute("aria-label", "An interactive Catchlight character who follows your cursor");
    const url = new URL(lan.file, new URL(import.meta.env.BASE_URL, location.href)).href;
    const file = downloadModel(url, lan.name, lan.size, (_label, _detail, fraction) => setProgress(fraction));
    // Told of by the player, which opens the GPU meanwhile.
    file.catch(() => {});
    Promise.all([
      import("@catchlight/player"),
      import("@catchlight/wasm/player.js").then(async wasm => { await wasm.default(); return wasm; }),
    ]).then(async ([{ Player }, wasm]) => {
      if (disposed) return;
      const created = await Player.create(wasm, canvas, file, { background: "transparent" });
      if (disposed) { created.dispose(); return; }
      made = created;
      created.setCamera(BUST);
      created.setBlinking(true);
      created.setHeadTurn(HEAD_TURN);
      created.express(mood.current, { fade: 0 });
      // Under the overlay and the labels, which come after the poster.
      host.current!.querySelector("img")!.after(canvas);
      stage.current = canvas;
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
    const canvas = stage.current!;
    const controller = new AbortController();
    const { signal } = controller;

    // Each idle clip ends at rest, so the next can start where it stopped.
    const idles = player.clips().filter(clip => clip.startsWith("idle"));
    let next = 0;
    const idle = setInterval(() => {
      if (idles.length && !player.playing()) player.play(idles[next++ % idles.length]!);
    }, 250);

    const look = (event: PointerEvent) => {
      const box = canvas.getBoundingClientRect();
      player.lookAt(event.clientX - box.left, event.clientY - box.top);
    };
    window.addEventListener("pointermove", look, { signal });
    // A finger lifts without leaving, so a touch ends the look as a mouse leaving does.
    window.addEventListener("pointerup", event => { if (event.pointerType !== "mouse") player.lookAt(); }, { signal });
    document.documentElement.addEventListener("pointerleave", () => player.lookAt(), { signal });

    let tester: Promise<HitTester> | undefined;
    let settling: ReturnType<typeof setTimeout> | undefined;
    canvas.addEventListener("click", event => {
      tester ??= player.hitTester({ detail: 4 });
      void tester.then(hits => {
        const touch = hits.touch(event.offsetX, event.offsetY);
        if (!touch) return;
        setTouched(true);
        // Long hair hangs over her head and is not in its zone, so any part under the point counts.
        const head = touch.parts.some(part => part.zones.includes("head"));
        player.express(head ? "happy" : "surprised");
        clearTimeout(settling);
        settling = setTimeout(() => player.express(mood.current), 1600);
      }, () => {});
    }, { signal });

    let seen = true;
    const rest = () => {
      resting.current = !seen || document.hidden;
      if (resting.current) player.pause(); else player.resume();
    };
    const watcher = new IntersectionObserver(([entry]) => { seen = entry!.isIntersecting; rest(); });
    watcher.observe(canvas);
    document.addEventListener("visibilitychange", rest, { signal });

    return () => {
      controller.abort();
      watcher.disconnect();
      clearInterval(idle);
      clearTimeout(settling);
    };
  }, [player]);

  useEffect(() => {
    if (!player) return;
    const target = meshed ? 1 : 0;
    const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
    let frame = 0;
    let last: number | undefined;
    const pull = (now: number) => {
      const step = calm ? 1 : (now - (last ?? now)) / 500;
      last = now;
      pulled.current = Math.max(0, Math.min(1, pulled.current + (target - pulled.current > 0 ? step : -step)));
      player.setCamera(pulledBack(pulled.current));
      if (pulled.current !== target) frame = requestAnimationFrame(pull);
    };
    if (pulled.current !== target) frame = requestAnimationFrame(pull);
    return () => cancelAnimationFrame(frame);
  }, [player, meshed]);

  useEffect(() => {
    const pen = overlay.current?.getContext("2d");
    if (!player || !meshed || !pen) return;
    // Asked for after the player's own frame, so the sketch is of the pose just drawn.
    let frame = requestAnimationFrame(function draw() {
      frame = requestAnimationFrame(draw);
      if (!resting.current) sketch(player, pen);
    });
    return () => {
      cancelAnimationFrame(frame);
      pen.resetTransform();
      pen.clearRect(0, 0, pen.canvas.width, pen.canvas.height);
    };
  }, [player, meshed]);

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
        <img className="home-stage-poster" src={poster} alt={player ? "" : "A Catchlight character"}
          width="924" height="1050" />
        {player && <span className="home-stage-tier">Live · {TIER[player.gpuTier] ?? player.gpuTier}</span>}
        {player && <canvas className="home-stage-overlay" ref={overlay} aria-hidden="true" />}
        {player && (
          <button type="button" className="home-stage-mesh" aria-pressed={meshed}
            onClick={() => { setMeshed(!meshed); setTouched(true); }}>Mesh</button>
        )}
        {player && meshed && (
          <span className="home-stage-hint home-stage-key">
            <i style={{ background: MESH }} />Mesh<i style={{ background: SPRING }} />Hair physics
          </span>
        )}
        {player && !touched && <span className="home-stage-hint">Move your cursor or tap her</span>}
        {loading && (
          <span className="home-stage-loading" role="status">
            Loading{progress === undefined ? "…" : ` · ${Math.floor(progress * 100)}%`}
          </span>
        )}
        {!awake && (
          <button type="button" className="home-stage-wake" onClick={() => setAwake(true)}>Start live demo</button>
        )}
        {failed && (
          <span className="home-stage-loading" role="alert">
            Your browser needs WebGPU or WebGL2 to animate the character.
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
