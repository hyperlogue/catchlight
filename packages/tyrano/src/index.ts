import init from "@catchlight/wasm/mesh.js";
import { actor, type State } from "./actor";
import { revealedText, type Dialogue } from "./speech";

type Params = Record<string, string>;

interface Kag extends Dialogue {
  array_white_attr: string[];
  ftag: {
    master_tag: Record<string, { pm: Params; start(pm: Params): void }>;
    nextOrder(): void;
  };
  layer: { getLayer(layer: string, page: "fore"): { 0: HTMLElement } | undefined };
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

function install(kag: Kag) {
  const { master_tag: tags } = kag.ftag;
  if (tags.cl_show) return;
  const text = revealedText(kag);
  const actors = new Map<string, ReturnType<typeof actor>>();
  const models = new Map<string, { data: Promise<ArrayBuffer>; users: number }>();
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
    // Count pending mounts too. A restore can start several instances of
    // the same model before the first download has finished.
    const source = models.get(state.storage) ?? { data: bytes(state.storage), users: 0 };
    models.set(state.storage, source);
    source.users++;
    const release = () => {
      if (--source.users === 0) models.delete(state.storage);
    };
    let mounted = false;
    try {
      const [memory, model] = await Promise.all([wasm(), source.data]);
      if (current !== generation || !canvas.isConnected) return;
      hide(state.id);
      const instance = actor(canvas, state, model, memory, kag, text, () => hide(state.id));
      actors.set(state.id, {
        ...instance,
        dispose() { release(); instance.dispose(); },
      });
      mounted = true;
    } finally {
      if (!mounted) release();
    }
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
      await mount(canvas, {
        id, storage: pm.storage || "", clip: pm.clip || "", expression: "", talking: false,
        zone: pm.zone || "", blink: pm.blink !== "false", motion: pm.motion !== "false", reaction: pm.reaction || "",
      });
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
  tag("cl_expression", (pm, id) => character(id).express(pm.expression || "", Number(pm.weight || 1), Number(pm.fade || 0.25)));
  tag("cl_clip", (pm, id) => character(id).play(pm.clip || ""));
  tag("cl_look", (pm, id) => character(id).look(pm.target || "", Number(pm.turn || 1)));
  tag("cl_pose", (pm, id) => character(id).pose(pm.kind || "control", pm.name || "", pm.value ? Number(pm.value) : undefined));
  tag("cl_talk", (pm, id) => character(id).talk(pm.talking !== "false", pm.sebuf || ""));
  tag("cl_hide", (_, id) => hide(id));
}

install(TYRANO.kag);
