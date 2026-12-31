/** The homepage's making-of: how Lan was built from one drawing, a step at a time. */
import { useEffect, useRef, useState, type CSSProperties } from "react";
import eyes from "./made/eyes.webp";
import figure from "./made/figure.webp";
import head from "./made/head.webp";
import made from "./made/made.json";
import meshes from "./made/mesh.bin?url";
import mouths from "./made/mouths.webp";
import move from "./made/move.mp4";
import moved from "./made/move.webp";
import talk from "./made/talk.mp4";
import talked from "./made/talk.webp";

const SKILL = "https://github.com/hyperlogue/catchlight/tree/main/skills/author-catchlight-character";
const { counts } = made;
const count = (value: number) => value.toLocaleString("en");

type Shot = "figure" | "face" | "parts" | "move";
const STEPS: { shot: Shot; seconds: number; tag: string; title: string; text: string }[] = [
  {
    shot: "figure", seconds: 5, tag: "1 illustration", title: "Start with one illustration",
    text: "Hand your agent a single character illustration on a plain background. No layered PSD required.",
  },
  {
    shot: "figure", seconds: 9, tag: `${counts.layers} layers`, title: "Split into layers",
    text: `AI separates the artwork into ${counts.layers} layers and fills in hidden areas, like the face under her hair, so nothing leaves gaps when she moves.`,
  },
  {
    shot: "face", seconds: 9, tag: "9 mouth shapes", title: "Generate mouth shapes",
    text: `An image model generates what wasn’t in the original art: nine mouth shapes, which power ${counts.visemes} lip-sync visemes for speech. Closed eyes need no extra art. Her own lashes bend into every blink, smile, and sad look.`,
  },
  {
    shot: "parts", seconds: 9, tag: `${counts.parts} parts`, title: "Break into movable parts",
    text: `Auto-rigging divides those ${counts.layers} layers into ${counts.parts} movable parts. Each eye gets its own iris, highlights, lashes, and eyelids, while shadows and blush sit on separate layers.`,
  },
  {
    shot: "parts", seconds: 9, tag: `${count(counts.triangles)} triangles`, title: "Build the meshes",
    text: `Every part gets a triangle mesh (${count(counts.vertices)} vertices and ${count(counts.triangles)} triangles in total) so the artwork bends and deforms smoothly.`,
  },
  {
    shot: "move", seconds: 13, tag: `${counts.params} parameters`, title: "Rig motion and physics",
    text: `${counts.params} animation parameters drive the meshes—turning and nodding her head, tracking her eyes, and swaying her hair naturally with spring physics. Then the agent shows you its work in review clips, and you direct the rest.`,
  },
];

interface Sprite { name: string; box: number[]; at: number[]; z: number }

/** A picture cut from an atlas drawn at `scale`, placed in its scene at its depth. */
function sprite({ box, at, z }: Sprite, atlas: number[], scale: number): CSSProperties {
  return {
    left: box[0], top: box[1], width: box[2], height: box[3],
    backgroundPosition: `${-at[0]! / scale}px ${-at[1]! / scale}px`,
    backgroundSize: `${atlas[0]! / scale}px ${atlas[1]! / scale}px`,
    "--z": z,
  } as CSSProperties;
}

/** Edges per pixel past which full lines would paint a part solid. */
const DENSE = 0.05;

/**
 * Draws each part's mesh on its canvas. The file holds every part's vertices in eighths of a
 * pixel, then every part's edges as vertex pairs.
 */
function drawMeshes(buffer: ArrayBuffer, canvases: (HTMLCanvasElement | null)[]) {
  const points = new Int16Array(buffer);
  const pairs = new Uint16Array(buffer);
  let vertex = 0;
  let edge = made.head.parts.reduce((sum, part) => sum + part.mesh[0]! * 2, 0);
  for (const [index, part] of made.head.parts.entries()) {
    const [vertices, edges] = part.mesh as [number, number];
    const [width, height] = part.box.slice(2) as [number, number];
    const canvas = canvases[index];
    const pen = canvas?.getContext("2d");
    if (canvas && pen) {
      canvas.width = width;
      canvas.height = height;
      const dense = edges / (width * height) > DENSE;
      pen.strokeStyle = "#2f95ee";
      pen.lineWidth = dense ? 0.6 : 1.5;
      pen.globalAlpha = dense ? 0.3 : 1;
      pen.beginPath();
      for (let at = edge; at < edge + edges * 2; at += 2) {
        const from = vertex + pairs[at]! * 2;
        const to = vertex + pairs[at + 1]! * 2;
        pen.moveTo(points[from]! / 8, points[from + 1]! / 8);
        pen.lineTo(points[to]! / 8, points[to + 1]! / 8);
      }
      pen.stroke();
    }
    vertex += vertices * 2;
    edge += edges * 2;
  }
}

export function MakingOf() {
  const section = useRef<HTMLElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const canvases = useRef<(HTMLCanvasElement | null)[]>([]);
  const clips = useRef<Partial<Record<Shot, HTMLVideoElement | null>>>({});
  const [step, setStep] = useState(0);
  // Its pictures load once the section is near, and it plays only while seen.
  const [near, setNear] = useState(false);
  const [seen, setSeen] = useState(false);
  const [calm] = useState(() => matchMedia("(prefers-reduced-motion: reduce)").matches);
  const [auto, setAuto] = useState(!calm);
  const shot = STEPS[step]!.shot;

  useEffect(() => {
    const approach = new IntersectionObserver(([entry]) => {
      if (entry!.isIntersecting) { setNear(true); approach.disconnect(); }
    }, { rootMargin: "400px" });
    const watch = new IntersectionObserver(([entry]) => setSeen(entry!.isIntersecting), { threshold: 0.35 });
    approach.observe(section.current!);
    watch.observe(stage.current!);
    return () => { approach.disconnect(); watch.disconnect(); };
  }, []);

  useEffect(() => {
    const fit = () => {
      const { clientWidth: width, clientHeight: height } = stage.current!;
      stage.current!.style.setProperty("--figure-fit", String(height * 0.92 / made.figure.size[1]!));
      // The head's pictures stop at the chest, so they cover the stage and the cut stays below it.
      stage.current!.style.setProperty("--head-fit",
        String(Math.max(width / made.head.size[0]!, height / made.head.size[1]!)));
    };
    const sized = new ResizeObserver(fit);
    sized.observe(stage.current!);
    return () => sized.disconnect();
  }, []);

  useEffect(() => {
    if (!near) return;
    let live = true;
    fetch(meshes).then(response => response.arrayBuffer())
      .then(buffer => { if (live) drawMeshes(buffer, canvases.current); }, () => {});
    return () => { live = false; };
  }, [near]);

  useEffect(() => {
    if (!auto || !seen) return;
    const next = setTimeout(() => setStep(now => (now + 1) % STEPS.length), STEPS[step]!.seconds * 1000);
    return () => clearTimeout(next);
  }, [auto, seen, step]);

  useEffect(() => {
    for (const [name, clip] of Object.entries(clips.current)) {
      if (!clip) continue;
      if (name === shot && seen && !calm) {
        clip.currentTime = 0;
        void clip.play().catch(() => {});
      } else {
        clip.pause();
      }
    }
  }, [shot, seen, calm]);

  const choose = (index: number) => { setAuto(false); setStep(index); };
  const pictures = near ? { "--figure": `url(${figure})`, "--head": `url(${head})` } : {};
  // A clip is fetched a step or two before it plays.
  const clip = (name: Shot, src: string, poster: string, from: number) => (
    <video ref={element => { clips.current[name] = element; }} src={near ? src : undefined}
      poster={near ? poster : undefined} muted loop playsInline preload={step >= from ? "auto" : "none"}
      controls={calm} />
  );
  return (
    <section className="home-section home-wrap home-made" id="how" aria-labelledby="how-title" ref={section}>
      <h2 id="how-title">From one illustration to a living character</h2>
      <p className="home-section-lede">She started as a single illustration. Here’s what an agent does with it in Catchlight Editor before the first review round.</p>
      <div className="home-made-body">
        <div className="home-made-stage" ref={stage} data-step={step} style={pictures as CSSProperties} aria-hidden="true">
          <div className="home-made-shot" data-shot="figure" data-on={shot === "figure" || undefined}>
            <div className="home-made-scene" style={{ width: made.figure.size[0], height: made.figure.size[1] }}>
              {made.figure.layers.map(layer => (
                <i key={layer.name}
                  style={sprite(layer, made.figure.atlas, made.figure.scale)} />
              ))}
            </div>
          </div>
          <div className="home-made-shot" data-shot="face" data-on={shot === "face" || undefined}>
            {clip("face", talk, talked, 0)}
            <figure className="home-made-card" data-card="eyes">
              <img src={near ? eyes : undefined} alt="" width="540" height="350" />
              <figcaption>Her own lashes</figcaption>
            </figure>
            <figure className="home-made-card" data-card="mouths">
              <img src={near ? mouths : undefined} alt="" width="540" height="360" />
              <figcaption>Nine mouth shapes</figcaption>
            </figure>
          </div>
          <div className="home-made-shot" data-shot="parts" data-on={shot === "parts" || undefined}>
            <div className="home-made-scene" style={{ width: made.head.size[0], height: made.head.size[1] }}>
              {made.head.parts.map((part, index) => (
                <i key={part.name} data-shade={part.shade || undefined}
                  style={sprite(part, made.head.atlas, 1)}>
                  <canvas ref={element => { canvases.current[index] = element; }} />
                </i>
              ))}
            </div>
          </div>
          <div className="home-made-shot" data-shot="move" data-on={shot === "move" || undefined}>
            {clip("move", move, moved, 3)}
          </div>
          <span className="home-made-tag">{STEPS[step]!.tag}</span>
        </div>
        <ol className="home-made-steps">
          {STEPS.map(({ title, text, seconds }, index) => (
            <li key={title} data-current={index === step || undefined}>
              <button type="button" aria-current={index === step ? "step" : undefined} onClick={() => choose(index)}>
                <span className="home-made-number">{index + 1}</span>
                <span className="home-made-title">{title}</span>
              </button>
              <p><strong>{title}</strong>{text}</p>
              {index === step && auto && (
                <span className="home-made-timer" key={String(seen)} data-running={seen || undefined}
                  style={{ animationDuration: `${seconds}s` }} />
              )}
            </li>
          ))}
        </ol>
      </div>
      <p className="home-links">
        <a href="?demo=editor">Watch an agent and a person review her</a>
        <a href={SKILL}>Give your agent the authoring skill</a>
      </p>
    </section>
  );
}
