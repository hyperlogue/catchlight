import init, { MeshPlayer } from "@catchlight/wasm/mesh.js";
import { renderer } from "./renderer";

type Params = Record<string, string>;

interface Kag {
  array_white_attr: string[];
  ftag: {
    master_tag: Record<string, { pm: Params; start(pm: Params): void }>;
    nextOrder(): void;
  };
  layer: { getLayer(layer: string, page: "fore"): { 0: HTMLElement } | undefined };
  on(event: string, fn: () => void): void;
}

interface State {
  id: string;
  storage: string;
  clip: string;
  expression: string;
  talking: boolean;
}

declare const TYRANO: { kag: Kag };

// Desktop exports can run under file://, where fetch cannot load local files.
function bytes(path: string): Promise<ArrayBuffer> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("GET", "./data/others/" + path);
    xhr.responseType = "arraybuffer";
    const fail = () => reject(Error("Cannot load " + path + " (" + xhr.status + ")"));
    xhr.onerror = xhr.onabort = xhr.ontimeout = fail;
    xhr.timeout = 30000;
    xhr.onload = () => {
      if ((xhr.status === 200 || xhr.status === 0) && xhr.response?.byteLength) resolve(xhr.response);
      else fail();
    };
    xhr.send();
  });
}

let runtime: Promise<WebAssembly.Memory> | undefined;
function wasm() {
  return runtime ??= bytes("plugin/catchlight/mesh_bg.wasm")
    .then(module_or_path => init({ module_or_path }))
    .then(module => module.memory)
    .catch(error => { runtime = undefined; throw error; });
}

function actor(
  canvas: HTMLCanvasElement,
  state: State,
  model: ArrayBuffer,
  memory: WebAssembly.Memory,
  detach: () => void,
) {
  // Tyrano captures the canvas between animation frames for save thumbnails.
  const gl = canvas.getContext("webgl2", { antialias: false, depth: false, preserveDrawingBuffer: true });
  if (!gl) throw Error("Catchlight requires WebGL 2");
  let handle = 0;
  let player: MeshPlayer | undefined;
  function dispose() {
    cancelAnimationFrame(handle);
    player?.free();
    player = undefined;
    gl?.getExtension("WEBGL_lose_context")?.loseContext();
    canvas.remove();
  }
  try {
    const puppet = new MeshPlayer(new Uint8Array(model), gl.getParameter(gl.MAX_TEXTURE_SIZE));
    player = puppet;
    const draw = renderer(gl, puppet, memory);
    const save = () => { canvas.dataset.catchlight = JSON.stringify(state); };
    function express(name: string, seconds = 0.18) {
      if (!puppet.express(name, seconds)) throw Error("Unknown expression: " + name);
      state.expression = name;
      save();
    }
    function talk(enabled: boolean) {
      state.talking = enabled;
      if (!enabled) puppet.control("mouth_open");
      save();
    }
    if (state.clip && !puppet.play(state.clip)) throw Error("Unknown clip: " + state.clip);
    puppet.blink(true);
    express(state.expression, 0);
    let last = performance.now();
    function tick(now: number) {
      if (!canvas.isConnected) {
        detach();
        return;
      }
      const dt = Math.max(0, Math.min(0.1, (now - last) / 1000));
      last = now;
      if (state.talking) {
        const open = 0.4 + 0.32 * Math.sin(now * 0.035) + 0.18 * Math.sin(now * 0.019);
        puppet.control("mouth_open", Math.max(0, open));
      }
      draw(dt);
      handle = requestAnimationFrame(tick);
    }
    tick(last);
    canvas.dataset.catchlightReady = "true";
    return { express, talk, dispose };
  } catch (error) {
    dispose();
    throw error;
  }
}

function install(kag: Kag) {
  const { master_tag: tags } = kag.ftag;
  if (tags.cl_show) return;
  const actors = new Map<string, ReturnType<typeof actor>>();
  let generation = 0;
  let restoring = Promise.resolve();
  const report = (error: unknown) => console.error("[Catchlight]", error);

  function hide(id: string) {
    actors.get(id)?.dispose();
    actors.delete(id);
  }

  async function mount(canvas: HTMLCanvasElement, state: State) {
    const current = generation;
    if (!state.id || !/^[^:/\\]+(?:\/[^:/\\]+)*\.clm$/i.test(state.storage)
        || state.storage.split("/").includes("..") || /[%?#]/.test(state.storage)) {
      throw Error("Provide a character id and a .clm path relative to data/others");
    }
    const [memory, model] = await Promise.all([wasm(), bytes(state.storage)]);
    if (current !== generation || !canvas.isConnected) return;
    hide(state.id);
    actors.set(state.id, actor(canvas, state, model, memory, () => hide(state.id)));
  }

  // Tyrano saves the layer DOM. Keep only the authored pose in the save and
  // recreate transient canvas resources when Tyrano replaces its layers.
  kag.array_white_attr.push("data-catchlight");
  kag.on("load-start", () => {
    generation++;
    for (const id of actors.keys()) hide(id);
  });
  kag.on("load-beforemaking", () => {
    const saved = document.querySelectorAll<HTMLCanvasElement>("#tyrano_base canvas[data-catchlight]");
    restoring = Promise.all(Array.from(saved, async canvas => {
      try {
        await mount(canvas, JSON.parse(canvas.dataset.catchlight!));
      } catch (error) {
        canvas.remove();
        report(error);
      }
    })).then(() => {});
  });

  function tag(name: string, run: (pm: Params, id: string) => void | Promise<void>) {
    tags[name] = {
      pm: {},
      async start(pm) {
        const current = generation;
        try {
          await restoring;
          if (current === generation) await run(pm, pm.id || "lead");
        } catch (error) {
          report(error);
        }
        if (current === generation) kag.ftag.nextOrder();
      },
    };
  }

  tag("cl_show", async (pm, id) => {
    const layer = pm.layer || "0";
    const parent = /^\d+$/.test(layer) && kag.layer.getLayer(layer, "fore")?.[0];
    if (!parent) throw Error("Unknown character layer: " + layer);
    const canvas = document.createElement("canvas");
    const width = Number(pm.width || 640), height = Number(pm.height || 720);
    if (![width, height].every(n => Number.isInteger(n) && n > 0 && n <= 4096)) {
      throw Error("Invalid character canvas dimensions");
    }
    canvas.width = width;
    canvas.height = height;
    canvas.style.position = "absolute";
    canvas.style.pointerEvents = "none";
    canvas.style.left = Number(pm.x || 0) + "px";
    canvas.style.top = Number(pm.y || 0) + "px";
    parent.append(canvas);
    try {
      await mount(canvas, { id, storage: pm.storage || "", clip: pm.clip || "", expression: "", talking: false });
      parent.style.display = "";
      parent.setAttribute("l_visible", "true");
    } catch (error) {
      canvas.remove();
      throw error;
    }
  });
  function character(id: string) {
    const instance = actors.get(id);
    if (!instance) throw Error("Unknown character: " + id);
    return instance;
  }
  tag("cl_expression", (pm, id) => character(id).express(pm.expression || ""));
  tag("cl_talk", (pm, id) => character(id).talk(pm.talking !== "false"));
  tag("cl_hide", (_, id) => hide(id));
}

install(TYRANO.kag);
