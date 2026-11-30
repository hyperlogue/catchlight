/** Lip sync on the bundled Lan rig through `startLipSync`; drives the replica only. */
import { startLipSync } from "@catchlight/editor-core";
import type { Camera, LipSync, Session, ShapeReader } from "@catchlight/editor-core";
import { useEditor, Viewport } from "@catchlight/editor-web";
import { useEffect, useRef, useState } from "react";
import { TierBadge, useGpuTier } from "./face-stats.js";
import en from "./voices/en.m4a?url";
import ja from "./voices/ja.m4a?url";
import zh from "./voices/zh.m4a?url";

/** Lan's face, a little below centre so the mouth sits mid-frame. */
const MOUTH_CAMERA: Camera = { center: [-3, 800], height: 400 };

const SAMPLES = [
  { id: "en", label: "English", url: en },
  { id: "zh", label: "中文", url: zh },
  { id: "ja", label: "日本語", url: ja },
] as const;

const READERS: { id: ShapeReader; label: string; about: string }[] = [
  { id: "fitted", label: "Network", about: "A small network fitted to speech. Steadier; the default." },
  { id: "formants", label: "Formants", about: "Reads the vowel from its resonances, with no fitted data." },
];

const SHAPES = [
  { name: "ae", label: "open" },
  { name: "iy", label: "wide" },
  { name: "uw", label: "round" },
  { name: "ss", label: "hiss" },
] as const;

type Listening = "audio" | "microphone" | "off";

export function LipSyncDemo({ session }: { session: Session }) {
  const editor = useEditor();
  const tier = useGpuTier(editor);
  const audio = useRef<HTMLAudioElement>(null);
  const [sample, setSample] = useState<string>("en");
  const [file, setFile] = useState<{ name: string; url: string }>();
  const [listening, setListening] = useState<Listening>("audio");
  const [reader, setReader] = useState<ShapeReader>("fitted");
  const [delaySound, setDelaySound] = useState(true);
  const [sync, setSync] = useState<LipSync>();
  const [error, setError] = useState("");
  const fromAudio = listening === "audio";

  useEffect(() => {
    if (listening === "off") return;
    if (!fromAudio) audio.current?.pause();
    let cancelled = false;
    let started: LipSync | undefined;
    setError("");
    startLipSync(session, fromAudio ? audio.current! : undefined, { reader, delaySound: fromAudio && delaySound })
      .then(s => {
        if (cancelled) s.stop();
        else setSync(started = s);
      })
      .catch(cause => {
        if (cancelled) return;
        setError(cause instanceof Error ? cause.message : String(cause));
        setListening("off");
      });
    return () => {
      cancelled = true;
      started?.stop();
      setSync(undefined);
    };
  }, [session, listening, fromAudio, reader, delaySound]);

  useEffect(() => () => { if (file) URL.revokeObjectURL(file.url); }, [file]);

  const src = file?.url ?? SAMPLES.find(s => s.id === sample)!.url;
  const choose = (next: () => void) => {
    next();
    setListening("audio");
  };

  return <main className="face-demo lipsync-demo">
    <div className="face-stage">
      <Viewport.Root session={session} defaultCamera={MOUTH_CAMERA} aria-label="Lan speaking" onError={cause => setError(String(cause))} />
      <TierBadge tier={tier} />
      <Meters sync={sync} />
    </div>
    <aside className="face-controls">
      <p className="eyebrow">LIP SYNC</p><h1>Any voice.<br />Lan’s mouth.</h1>
      <p>Play a voice and Lan speaks it. The mouth is read from the sound alone, so any language works.</p>

      <h2>Voice</h2>
      <div className="choices" role="group" aria-label="Sample voice">
        {SAMPLES.map(s => <button type="button" key={s.id} className="choice"
          aria-pressed={fromAudio && !file && sample === s.id}
          onClick={() => choose(() => { setFile(undefined); setSample(s.id); })}>{s.label}</button>)}
        <label className="choice" data-active={fromAudio && file ? "" : undefined}>
          Your file
          <input type="file" accept="audio/*" onChange={e => {
            const picked = e.currentTarget.files?.[0];
            if (picked) choose(() => setFile({ name: picked.name, url: URL.createObjectURL(picked) }));
            e.currentTarget.value = "";
          }} />
        </label>
        <button type="button" className="choice" aria-pressed={listening === "microphone"}
          onClick={() => setListening(listening === "microphone" ? "audio" : "microphone")}>Microphone</button>
      </div>
      <audio ref={audio} src={src} controls preload="auto" hidden={!fromAudio}
        aria-label={file ? file.name : "Sample voice"} onPlay={() => setListening("audio")} />
      {listening === "microphone" && <p role="status">Listening to your microphone. Speak to Lan.</p>}
      {error && <p role="alert" className="camera-error">{error}</p>}

      <h2>Reader</h2>
      <div className="choices" role="radiogroup" aria-label="Shape reader">
        {READERS.map(r => <button type="button" role="radio" key={r.id} className="choice" aria-checked={reader === r.id}
          aria-pressed={reader === r.id} title={r.about} onClick={() => setReader(r.id)}>{r.label}</button>)}
      </div>
      <p className="choice-about">{READERS.find(r => r.id === reader)!.about}</p>

      <div className="face-toggles">
        <label><input type="checkbox" role="switch" checked={delaySound} disabled={!fromAudio}
          onChange={e => setDelaySound(e.target.checked)} />Delay the sound to meet the mouth</label>
      </div>
      <p className="choice-about">
        Reading a mouth takes about 50 ms. A file can be held back that long; a live microphone cannot.
      </p>

      <h2>The code</h2>
      <pre className="lipsync-code"><code>{snippet(listening, reader, fromAudio && delaySound)}</code></pre>
      <p className="privacy-note">Audio stays in your browser. The microphone is used only while it is on.</p>
    </aside>
  </main>;
}

function snippet(listening: Listening, reader: ShapeReader, delaySound: boolean): string {
  const options = [reader === "fitted" ? "" : `reader: "${reader}"`, delaySound ? "delaySound: true" : ""].filter(Boolean);
  const source = listening === "microphone" ? "undefined /* microphone */" : "audioElement";
  return `import { startLipSync } from "@catchlight/editor-core";

const sync = await startLipSync(session, ${source}${options.length ? `, {\n  ${options.join(",\n  ")},\n}` : ""});
sync.voice; // { level, visemes: { ae, iy, uw, ss } }
sync.stop();`;
}

/** The voice's level and each shape's weight, refreshed every frame. */
function Meters({ sync }: { sync: LipSync | undefined }) {
  const [voice, setVoice] = useState(sync?.voice);
  useEffect(() => {
    if (!sync) { setVoice(undefined); return; }
    let frame = 0;
    const tick = () => { setVoice(sync.voice); frame = requestAnimationFrame(tick); };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [sync]);
  const rows: [string, number][] = [
    ["level", voice?.level ?? 0],
    ...SHAPES.map(({ name, label }) => [`${name} ${label}`, voice?.visemes[name] ?? 0] as [string, number]),
  ];
  return <dl className="lipsync-meters" aria-label="Lip sync weights">
    {rows.map(([label, value]) => <div key={label}>
      <dt>{label}</dt>
      <dd><span className="bar"><i style={{ inlineSize: `${Math.round(value * 100)}%` }} /></span></dd>
    </div>)}
  </dl>;
}
