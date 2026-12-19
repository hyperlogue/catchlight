import { ScenePlayer, type Camera, type SceneRecipe } from "@catchlight/player";
import * as wasm from "@catchlight/wasm/player.js";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import cafeUrl from "../../../assets/scenes/cafe.clm?url";
import { lan, loadExample, type Example } from "./examples.js";
import { TierBadge } from "./face-stats.js";
import "./scene-demo.css";

declare const __CATCHLIGHT_CAFE_SIZE__: number;
const recipeUrl = `${import.meta.env.BASE_URL}models/cafe.json`;
const models: Record<string, Example> = {
  "cafe.clm": { file: cafeUrl, name: "Café.clm", size: __CATCHLIGHT_CAFE_SIZE__ },
  "lan.clm": lan,
};

export async function openScene(canvas: HTMLCanvasElement) {
  const response = await fetch(recipeUrl);
  if (!response.ok) throw new Error(`Could not load the café scene (${response.status})`);
  const recipe: SceneRecipe = await response.json();
  const player = await ScenePlayer.create(wasm, canvas);
  try {
    player.blurMode = "disk";
    await player.setRecipe(recipe, file => {
      const model = models[file];
      if (!model) throw new Error(`Missing café model: ${file}`);
      return loadExample(model);
    });
    if (!player.actor().play("cafe_idle") || !player.actor("hostess").play("idle")) {
      throw new Error("Missing café or character animation");
    }
    player.actor("hostess").setControl("mouth_smile", 1);
    const { layout, camera } = player.info;
    const subjects = framing.map(subject => {
      const plane = layout.planes.find(p => p.layers.some(l => l.id === subject.layer));
      if (!plane) throw new Error(`Missing café layer: ${subject.layer}`);
      return { ...subject, plane: plane.id, depth: plane.depth };
    });
    return {
      title: "Scene demo",
      player,
      view: <SceneDemo scene={player} canvas={canvas} wide={camera} subjects={subjects} />,
    };
  } catch (cause) {
    player.dispose();
    throw cause;
  }
}

type Subject = { label: string; layer: string; center: Camera["center"] };
const framing: Subject[] = [
  { label: "Harbor", layer: "background", center: [-300, 700] },
  { label: "Window", layer: "interior", center: [360, 792] },
  { label: "Flowers", layer: "flowers", center: [-150, 740] },
  { label: "Host", layer: "characters", center: [0, 754] },
  { label: "Tea", layer: "foreground", center: [-344, 416] },
  { label: "Cat", layer: "foreground", center: [350, 392] },
];

function SceneDemo({ scene, canvas, wide, subjects }: {
  scene: ScenePlayer;
  canvas: HTMLCanvasElement;
  wide: Camera & { defocus_strength: number };
  subjects: (Subject & { plane: string; depth: number })[];
}) {
  const stage = useRef<HTMLDivElement>(null);
  const host = subjects.find(s => s.layer === "characters")!;
  const [subject, setSubject] = useState(host);
  const [close, setClose] = useState(false);
  const [disk, setDisk] = useState(true);
  const [blur, setBlur] = useState(wide.defocus_strength);
  const [lean, setLean] = useState(0);
  const [dolly, setDolly] = useState(0);

  useLayoutEffect(() => {
    stage.current!.append(canvas);
    canvas.dataset.catchlightViewport = "";
    canvas.setAttribute("aria-label", "A café overlooking the harbor, with a sleeping cat on the counter");
    const pick = (event: MouseEvent) => {
      const rect = canvas.getBoundingClientRect();
      const point: [number, number] = [event.clientX - rect.left, event.clientY - rect.top];
      const hit = scene.pick(point);
      const candidates = subjects.filter(s => s.layer === hit?.layer);
      const first = candidates[0];
      if (!first) return;
      // Tea and cat share the counter plane. Pan to the nearer subject in world space.
      const x = scene.worldAt(point, first.plane)[0];
      setSubject(candidates.reduce((a, b) => Math.abs(x - a.center[0]) < Math.abs(x - b.center[0]) ? a : b));
    };
    canvas.addEventListener("click", pick);
    return () => { canvas.removeEventListener("click", pick); canvas.remove(); };
  }, [canvas, scene, subjects]);

  useEffect(() => { scene.blurMode = disk ? "disk" : "gaussian"; }, [scene, disk]);
  useEffect(() => { scene.camera.defocusStrength = blur; }, [scene, blur]);
  useEffect(() => { scene.camera.dolly = dolly / 1000; }, [scene, dolly]);
  useEffect(() => { scene.camera.observer = [lean * 0.0003, 0]; }, [scene, lean]);

  useEffect(() => {
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    scene.camera.moveTo(close ? { center: subject.center, height: 646 } : { center: wide.center, height: wide.height },
      { duration: reduced ? 0 : 0.75 });
  }, [scene, subject, close, wide]);

  useEffect(() => {
    const from = scene.camera.focusDepth;
    if (from === subject.depth) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
      scene.camera.focusDepth = subject.depth;
      return;
    }
    const start = performance.now();
    const pull = (now: number) => {
      const t = Math.min(1, Math.max(0, (now - start) / 650));
      scene.camera.focusDepth = from + (subject.depth - from) * t * t * (3 - 2 * t);
      if (t < 1) frame = requestAnimationFrame(pull);
    };
    let frame = requestAnimationFrame(pull);
    return () => cancelAnimationFrame(frame);
  }, [scene, subject.depth]);

  const reset = () => {
    setSubject(host);
    setClose(false);
    setLean(0);
    setDolly(0);
    setBlur(wide.defocus_strength);
    setDisk(true);
  };

  return <main className="face-demo scene-demo">
    <div className="face-stage scene-stage">
      <div className="scene-image" ref={stage} />
      <TierBadge tier={scene.tier} />
    </div>
    <aside className="face-controls">
      <p className="eyebrow">INTERACTIVE SCENE</p>
      <h1>Lighthouse Café</h1>
      <p>Tap the scene to shift focus. Try a close-up of the cat, then look out toward the lighthouse.</p>

      <h2>Focus</h2>
      <div className="choices scene-focus" role="group" aria-label="Focus">
        {subjects.map(s => <button key={s.label} type="button" className="choice"
          aria-pressed={subject === s} onClick={() => setSubject(s)}>{s.label}</button>)}
      </div>

      <h2>Camera</h2>
      <div className="choices" role="group" aria-label="Camera">
        <button type="button" className="choice" aria-pressed={!close} onClick={() => setClose(false)}>Wide</button>
        <button type="button" className="choice" aria-pressed={close} onClick={() => setClose(true)}>Close-up</button>
      </div>
      <label className="scene-slider">Viewpoint
        <input type="range" min="-100" max="100" value={lean} onChange={e => setLean(e.target.valueAsNumber)} />
      </label>
      <label className="scene-slider">Dolly
        <input type="range" min="-80" max="80" value={dolly} onChange={e => setDolly(e.target.valueAsNumber)} />
      </label>
      <p className="choice-about">Move sideways with Viewpoint or lean forward and back with Dolly. Watch the flowers against the harbor.</p>
      <label className="scene-slider">Blur
        <input type="range" min="0" max="52" value={Math.round(blur * 10000)}
          onChange={e => setBlur(e.target.valueAsNumber / 10000)} />
      </label>
      <div className="face-toggles">
        <label><input type="checkbox" role="switch" checked={disk}
          onChange={e => setDisk(e.target.checked)} />Disk bokeh</label>
      </div>
      <button type="button" className="choice" onClick={reset}>Reset view</button>

      <h2>Example files</h2>
      <div className="scene-downloads">
        <a href={cafeUrl} download="cafe.clm">Café</a>
        <a href={lan.file} download="lan.clm">Character</a>
        <a href={recipeUrl} download="cafe.json">Scene recipe</a>
      </div>
      <p className="choice-about">Save all three files in the same folder.</p>
    </aside>
  </main>;
}
