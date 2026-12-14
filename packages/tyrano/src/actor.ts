import type { Param, Touch } from "@catchlight/player";
import { MeshPlayer } from "@catchlight/wasm/mesh.js";
import { renderer } from "./renderer";
import { speech, type Dialogue, type TextReveal } from "./speech";

interface Pose {
  kind: string;
  name: string;
  value: number;
}

export interface State {
  id: string;
  storage: string;
  clip: string;
  expression: string;
  weight?: number;
  talking: boolean;
  sebuf?: string;
  zone?: string;
  blink?: boolean;
  motion?: boolean;
  reaction?: string;
  target?: string;
  turn?: number;
  poses?: Pose[];
}

function apply(player: MeshPlayer, kind: string, name: string, value?: number): number | undefined {
  if (!name || (value !== undefined && !Number.isFinite(value))) throw Error("Invalid pose");
  switch (kind) {
    case "control":
      if (!player.controls().includes(name)) throw Error("Unknown control: " + name);
      player.control(name, value);
      break;
    case "expression":
      if (!player.expressions().includes(name)) throw Error("Unknown expression: " + name);
      player.expression_weight(name, value);
      break;
    case "viseme":
      if (!player.visemes().includes(name)) throw Error("Unknown viseme: " + name);
      player.viseme(name, value);
      break;
    case "param": {
      if (value === undefined) {
        const params: Param[] = JSON.parse(player.params());
        value = params.find(p => p.id === name)?.default;
      }
      if (value === undefined || !player.set_param(name, value)) throw Error("Unknown param: " + name);
      break;
    }
    default: throw Error("Unknown input: " + kind);
  }
  return value;
}

export function actor(
  canvas: HTMLCanvasElement,
  state: State,
  model: ArrayBuffer,
  memory: WebAssembly.Memory,
  kag: Dialogue,
  text: TextReveal,
  detach: () => void,
) {
  // Tyrano captures the canvas between animation frames for save thumbnails.
  const gl = canvas.getContext("webgl2", { antialias: false, depth: false, preserveDrawingBuffer: true });
  if (!gl) throw Error("Catchlight requires WebGL 2");
  const events = new AbortController();
  let handle = 0;
  let player: MeshPlayer | undefined;
  let speaker: ReturnType<typeof speech> | undefined;
  function dispose() {
    cancelAnimationFrame(handle);
    events.abort();
    speaker?.dispose();
    player?.free();
    gl?.getExtension("WEBGL_lose_context")?.loseContext();
    canvas.remove();
  }
  try {
    const puppet = new MeshPlayer(new Uint8Array(model), gl.getParameter(gl.MAX_TEXTURE_SIZE));
    player = puppet;
    let view = renderer(gl, puppet, memory, state.zone);
    const mouth = speech(puppet, kag, text, (kind, name) =>
      state.poses?.find(p => p.kind === kind && p.name === name)?.value);
    speaker = mouth;
    const save = () => { canvas.dataset.catchlight = JSON.stringify(state); };
    let reaction = 0;
    function express(name: string, weight = 1, seconds = 0.25) {
      if (!Number.isFinite(weight) || !Number.isFinite(seconds) || seconds < 0) throw Error("Invalid expression settings");
      if (!puppet.express(name, seconds, weight)) throw Error("Unknown expression: " + name);
      reaction = 0;
      state.expression = name;
      state.weight = weight;
      save();
    }
    function talk(enabled: boolean, sebuf: string) {
      state.talking = enabled;
      state.sebuf = enabled ? sebuf : "";
      save();
    }
    function pose(kind: string, name: string, value?: number) {
      const applied = apply(puppet, kind, name, value);
      // A raw param set after a mapped control wins. Replay in author order.
      state.poses = (state.poses ?? []).filter(p => p.kind !== kind || p.name !== name);
      if (applied !== undefined) state.poses.push({ kind, name, value: applied });
      save();
    }

    const idles = puppet.clips().filter(name => name.startsWith("idle"));
    let next = 0;
    function play(clip: string) {
      next = 0;
      const name = clip === "idle*" ? idles[next++] : clip;
      if (!clip) puppet.stop();
      else if (!name || !puppet.play(name)) throw Error("Unknown clip: " + clip);
      state.clip = clip;
      save();
    }
    function look(target: string, turn: number) {
      if (!Number.isFinite(turn)) throw Error("Invalid head turn");
      if (!["", "pointer", "left", "right"].includes(target)) throw Error("Unknown gaze target: " + target);
      puppet.head_turn(turn);
      if (target === "left" || target === "right") {
        puppet.look_at(...view.world((target === "left" ? -0.3 : 1.3) * canvas.width, canvas.height * 0.3));
      } else puppet.look_at();
      state.target = target;
      state.turn = turn;
      save();
    }
    function point(e: PointerEvent) {
      const box = canvas.getBoundingClientRect();
      if (!box.width || !box.height) return;
      return view.world((e.clientX - box.left) * canvas.width / box.width, (e.clientY - box.top) * canvas.height / box.height);
    }
    const { signal } = events;
    let lost = false;
    canvas.addEventListener("webglcontextlost", event => {
      event.preventDefault();
      lost = true;
      delete canvas.dataset.catchlightReady;
    }, { signal });
    canvas.addEventListener("webglcontextrestored", () => {
      // Upload-only data was released after the original draw. Recreate
      // those buffers from cached bytes without resetting playback or audio.
      const resources = new MeshPlayer(new Uint8Array(model), gl.getParameter(gl.MAX_TEXTURE_SIZE));
      try {
        view = renderer(gl, puppet, memory, state.zone, resources);
        lost = false;
      } finally {
        resources.free();
      }
    }, { signal });
    window.addEventListener("pointermove", e => {
      if (state.target !== "pointer") return;
      const at = point(e);
      if (at) puppet.look_at(...at);
    }, { signal });
    function ahead() {
      if (state.target === "pointer") puppet.look_at();
    }
    window.addEventListener("pointerup", e => { if (e.pointerType !== "mouse") ahead(); }, { signal });
    document.documentElement.addEventListener("pointerleave", ahead, { signal });
    const onHead = state.reaction;
    if (onHead) {
      window.addEventListener("pointerdown", e => {
        if (e.button !== 0 || !e.isPrimary || !canvas.checkVisibility()) return;
        const box = canvas.getBoundingClientRect();
        if (e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom) return;
        const at = point(e);
        if (!at) return;
        const json = puppet.touch(...at);
        if (!json) return;
        const touch: Touch = JSON.parse(json);
        if (touch.parts.some(part => part.zones.includes("head")) && puppet.express(onHead, 0.14)) {
          reaction = performance.now() + 1100;
        }
        canvas.dispatchEvent(new CustomEvent("catchlight-touch", { bubbles: true, detail: { id: state.id, ...touch } }));
      }, { signal });
    }

    play(state.clip);
    puppet.blink(state.blink !== false);
    if (state.motion === false) puppet.motion(false);
    for (const p of state.poses ?? []) apply(puppet, p.kind, p.name, p.value);
    look(state.target || "", state.turn ?? 1);
    express(state.expression, state.weight, 0);
    let last = performance.now();
    function tick(now: number) {
      if (!canvas.isConnected) {
        detach();
        return;
      }
      const dt = Math.max(0, Math.min(0.1, (now - last) / 1000));
      last = now;
      if (reaction && now >= reaction) express(state.expression, state.weight);
      if (state.clip === "idle*" && !puppet.playing()) puppet.play(idles[next++ % idles.length]!);
      mouth.step(dt, state.talking, state.sebuf || kag.stat.map_vo.vochara[state.id]?.buf);
      if (!lost && !gl?.isContextLost()) {
        view.draw(view.upload(puppet.step(dt)));
        if (!canvas.dataset.catchlightReady) canvas.dataset.catchlightReady = "true";
      }
      handle = requestAnimationFrame(tick);
    }
    tick(last);
    return { express, talk, play, look, pose, dispose };
  } catch (error) {
    dispose();
    throw error;
  }
}
