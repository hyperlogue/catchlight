import type { NodeId, Session } from "@catchlight/editor-core";
import type { ScenePlayer, SceneRecipe } from "@catchlight/player";
import { useEffect, useRef, useState } from "react";

import type { ErrorHandler } from "./authoring.js";
import { Modal } from "./controls.js";
import { useEditor } from "./editor-context.js";
import { useRevision } from "./replica.js";

type Cast = Omit<SceneRecipe, "version" | "assets">;
interface Field {
  name: string;
  label: string;
  value: string;
  choices: string[];
}
interface Form {
  title: string;
  fields: Field[];
}
interface Group {
  title: string;
  cast: string | null;
  notes: string[];
  forms: Form[];
}
interface Panel {
  rev: number;
  scene: string;
  models: Record<string, number>;
  casts: Record<string, { revision: number; cast: Cast | null }>;
  groups: Group[];
  notes: string[];
}
interface Draft { source: Panel; cast: string | null; form: Form }
interface Preview { source: Panel; cast?: Cast; show?: string }

export function ScenePanel({ session, selected, onError }: {
  session: Session;
  selected?: NodeId | undefined;
  onError: ErrorHandler;
}) {
  const editor = useEditor();
  const rev = useRevision(session);
  const [panel, setPanel] = useState<Panel>();
  const [draft, setDraft] = useState<Draft>();
  const [preview, setPreview] = useState<Preview>();
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [tick, refresh] = useState(0);
  useEffect(() => editor.onSceneChanged(() => refresh(i => i + 1)), [editor]);
  useEffect(() => {
    let current = true;
    void session.queryServer({ cmd: "scene_panel", selection: selected ?? null }).then(body => {
      if (!current || body.result !== "scene") return;
      const next = body.data as Panel;
      if (next.rev === session.getRevision()) setPanel(next);
    }, cause => { if (current) onError(cause); });
    return () => { current = false; };
  }, [session, selected, rev, tick, onError]);
  async function submit({ source, cast, form }: Draft, data: FormData) {
    const fields = form.fields.map(f => ({ ...f, value: String(data.get(f.name) ?? "") }));
    const revision = cast ? source.casts[cast]?.revision ?? 0 : 0;
    setSaving(true);
    try {
      await session.send({
        cmd: "scene_apply",
        if_rev: source.rev,
        change: { models: source.models, cast, revision, form: { ...form, fields } },
      });
      setDraft(undefined);
      refresh(i => i + 1);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div data-catchlight-scene-panel="">
      {panel && <>
        <div data-catchlight-scene-actions="">
          <button type="button" onClick={() => setPreview({ source: panel })}>Preview</button>
          {selected && <button type="button" onClick={() => setPreview({ source: panel, show: selected })}>Show selection</button>}
          {Object.entries(panel.casts).map(([id, { cast }]) =>
            cast?.scene === panel.scene && <button key={id} type="button" onClick={() => setPreview({ source: panel, cast })}>Play {id}</button>)}
        </div>
        {panel.notes.map((note, i) => <p key={i}>{note}</p>)}
        {panel.groups.map((g, i) =>
          <details key={i + g.title} open={i === 0 ? true : undefined}>
            <summary>{g.title}</summary>
            {g.notes.map((note, j) => <p key={j}>{note}</p>)}
            <div data-catchlight-scene-actions="">
              {g.forms.map((form, j) => <button type="button" key={j} onClick={() => {
                setError("");
                setDraft({ source: panel, cast: g.cast, form });
              }}>{form.title}</button>)}
            </div>
          </details>)}
      </>}
      {draft && <Modal title={draft.form.title} onClose={() => setDraft(undefined)}>
        <form data-catchlight-scene-form="" onSubmit={event => {
          event.preventDefault();
          if (!saving) void submit(draft, new FormData(event.currentTarget));
        }}>
          {draft.form.fields.map(f => <label key={f.name}>{f.label}
            {f.choices.length
              ? <select name={f.name} defaultValue={f.value}>
                  {f.choices.map(value => <option key={value} value={value}>{value || "Inherit"}</option>)}
                </select>
              : <input name={f.name} defaultValue={f.value} />}
          </label>)}
          {!draft.form.fields.length && <p>Apply this change?</p>}
          {error && <p role="alert">{error}</p>}
          <div data-catchlight-dialog-actions="">
            <button type="button" onClick={() => setDraft(undefined)}>Cancel</button>
            <button type="submit" disabled={saving}>Apply</button>
          </div>
        </form>
      </Modal>}
      {preview && <Modal wide title="Scene preview" onClose={() => setPreview(undefined)}>
        <ScenePreview session={session} preview={preview} />
      </Modal>}
    </div>
  );
}

function ScenePreview({ session, preview }: { session: Session; preview: Preview }) {
  const editor = useEditor();
  const canvas = useRef<HTMLCanvasElement>(null);
  const [active, setActive] = useState<ScenePlayer>();
  const [error, setError] = useState("");
  const [clear, setClear] = useState(true);
  useEffect(() => {
    let closed = false;
    let player: ScenePlayer | undefined;
    const { source, cast, show } = preview;
    async function load() {
      if (!canvas.current) return;
      const next = await editor.attachScene(canvas.current);
      if (closed) { next.dispose(); return; }
      player = next;
      const keys = new Set([source.scene, ...cast?.placements?.map(p => p.model) ?? []]);
      const assets = Object.fromEntries([...keys].map(key => [key, key]));
      const recipe: SceneRecipe = { version: 1, assets, scene: source.scene, ...cast };
      if (show) {
        recipe.enabled = {};
        for (let node: string | undefined = show; node; node = session.nodeInfo(node)?.parent ?? undefined)
          recipe.enabled[node] = true;
      }
      next.viewport.setTransparent();
      await next.setRecipe(recipe, async key => {
        const if_rev = source.models[key];
        if (if_rev === undefined) throw new Error("Missing model " + key);
        const { payload } = await session.queryServerWith({ cmd: "scene_asset", model: key, if_rev });
        if (closed || !payload) throw new Error("Unable to load " + key);
        return payload;
      }, { previewStaleBindings: true });
      if (closed) return;
      if (!cast) next.camera.frame();
      setActive(next);
    }
    void load().catch(cause => { if (!closed) setError(String(cause)); });
    return () => { closed = true; player?.dispose(); };
  }, [editor, session, preview]);

  function adjust(action: (player: ScenePlayer) => void) {
    if (!active) return;
    try { action(active); setError(""); } catch (cause) { setError(String(cause)); }
  }
  return <>
    <canvas ref={canvas} data-catchlight-scene-preview="" />
    {error && <p role="alert">{error}</p>}
    {active?.info.warnings.map((warning, index) => <p key={index}>{warning}</p>)}
    {active && <div data-catchlight-scene-actions="">
      <button type="button" onClick={() => adjust(p => {
        if (clear) p.viewport.setBackground(1, 1, 1);
        else p.viewport.setTransparent();
        setClear(!clear);
      })}>{clear ? "White" : "Transparent"}</button>
      <button type="button" onClick={() => adjust(p => p.camera.frame([], { transition: {} }))}>Frame all</button>
      {active.castSlots.map(({ id, name }) => <button type="button" key={id}
        onClick={() => adjust(p => p.camera.frame([id], { transition: {} }))}>Frame {name}</button>)}
      {[-1, 1].map(d => <button key={"focus" + d} type="button"
        onClick={() => adjust(p => { p.camera.focusDepth += d * 0.25; })}>Focus {d < 0 ? "−" : "+"}</button>)}
      {[-1, 1].map(d => <button key={"blur" + d} type="button"
        onClick={() => adjust(p => { p.camera.defocusStrength = Math.max(0, p.camera.defocusStrength + d * 0.0025); })}>Blur {d < 0 ? "−" : "+"}</button>)}
      {[-1, 1].map(d => <button key={"eye" + d} type="button"
        onClick={() => adjust(p => { const [x,y] = p.camera.observer; p.camera.observer = [x + d * 0.05, y]; })}>Observer {d < 0 ? "←" : "→"}</button>)}
      {[-1, 1].map(d => <button key={"dolly" + d} type="button"
        onClick={() => adjust(p => { p.camera.dolly = Math.max(-0.95, p.camera.dolly + d * 0.05); })}>Dolly {d < 0 ? "out" : "in"}</button>)}
      {[-1, 1].map(d => <button key={"zoom" + d} type="button"
        onClick={() => adjust(p => { const {center,height} = p.camera.current; p.camera.moveTo({ center, height: height * 2 ** -d }); })}>Zoom {d < 0 ? "−" : "+"}</button>)}
    </div>}
  </>;
}
