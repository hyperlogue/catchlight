/**
 * Importing See-through layers: the artwork, the steps to run, and expression
 * art that is drawn or picked. Drawn pictures cost money, so they are kept
 * until other artwork is chosen, even when an import fails.
 */

import type {
  ExpressionArtKind,
  ImageModel,
  ImageModelChange,
  Layers,
  RigOptions,
  Session,
} from "@catchlight/editor-core";
import { useCallback, useEffect, useRef, useState } from "react";

import { useEditor } from "./editor-context.js";

export type ArtSource = "none" | "draw" | "file";

/** The expression art the web import offers; the head graph is the native Editor's. */
export type LayerArt = Exclude<ExpressionArtKind, "head_graph">;

export interface ArtChoice {
  readonly source: ArtSource;
  readonly drawn?: Uint8Array | undefined;
  readonly picked?: Uint8Array | undefined;
  readonly drawing: boolean;
  readonly error?: string | undefined;
}

export interface LayerImport {
  readonly layers: Layers | undefined;
  readonly options: RigOptions;
  readonly art: Readonly<Record<LayerArt, ArtChoice>>;
  readonly imageModel: ImageModel | undefined;
  /** An import is running, or a picture is being drawn or read. */
  readonly busy: boolean;
  /** Chosen files are being read; `busy` too. */
  readonly reading: boolean;
  readonly rigging: boolean;
  readonly error: string | undefined;
  chooseLayers(files: readonly File[]): Promise<void>;
  /** The drawing or the head cut-out that goes with the layers. */
  choosePicture(name: "drawing" | "head", file: File | undefined): Promise<void>;
  setOption(name: keyof RigOptions, on: boolean): void;
  setArtSource(art: LayerArt, source: ArtSource): void;
  chooseArt(art: LayerArt, file: File): Promise<void>;
  drawArt(art: LayerArt): Promise<Uint8Array | undefined>;
  refreshImageModel(): Promise<void>;
  changeImageModel(change: ImageModelChange): Promise<boolean>;
  /** Draws what is still missing, then rigs; nothing is rigged if a drawing fails. */
  start(): Promise<Session | undefined>;
}

const ART: readonly LayerArt[] = ["mouth_sheet", "closed_eyes"];
const DEFAULT_ART: ArtChoice = { source: "draw", drawing: false };

export function useLayerImport(): LayerImport {
  const editor = useEditor();
  const [layers, setLayers] = useState<Layers>();
  const [options, setOptions] = useState<RigOptions>({
    blush: true,
    hair_shadow: true,
    clothing_shadows: true,
    tune_hair: true,
  });
  const [art, setArt] = useState<Record<LayerArt, ArtChoice>>({
    mouth_sheet: DEFAULT_ART,
    closed_eyes: DEFAULT_ART,
  });
  const [imageModel, setImageModel] = useState<ImageModel>();
  const [reads, setReads] = useState(0);
  const [running, setRunning] = useState(false);
  const [rigging, setRigging] = useState(false);
  const [error, setError] = useState<string>();
  /** Counts changes of artwork, so a picture drawn from older artwork is dropped. */
  const artwork = useRef(0);
  /** Art last turned off by hand. Pictures found beside layers do not turn paid drawing back on. */
  const optedOut = useRef(new Set<LayerArt>());
  const lastModelChange = useRef<Promise<unknown>>(Promise.resolve());

  const change = (kind: LayerArt, to: Partial<ArtChoice>) =>
    setArt((all) => ({ ...all, [kind]: { ...all[kind], ...to } }));
  const forgetDrawn = () => {
    artwork.current += 1;
    for (const kind of ART) change(kind, { drawn: undefined, drawing: false, error: undefined });
  };
  const attempt = async <T>(task: () => Promise<T>): Promise<T | undefined> => {
    setError(undefined);
    try {
      return await task();
    } catch (cause) {
      setError(messageOf(cause));
      return undefined;
    }
  };
  const read = async <T>(task: () => Promise<T>): Promise<T | undefined> => {
    setReads((count) => count + 1);
    try {
      return await attempt(task);
    } finally {
      setReads((count) => count - 1);
    }
  };

  const refreshImageModel = useCallback(
    () =>
      editor.imageModel().then(setImageModel, (cause: unknown) => setError(messageOf(cause))),
    [editor],
  );
  useEffect(() => {
    artwork.current += 1;
    setLayers(undefined);
    optedOut.current.clear();
    setArt({ mouth_sheet: DEFAULT_ART, closed_eyes: DEFAULT_ART });
    setImageModel(undefined);
    setError(undefined);
  }, [editor]);

  const drawArt = async (kind: LayerArt): Promise<Uint8Array | undefined> => {
    if (!layers) return undefined;
    const from = artwork.current;
    const finish = (to: Partial<ArtChoice>) => {
      if (from === artwork.current) change(kind, { ...to, drawing: false });
    };
    change(kind, { drawing: true, error: undefined });
    try {
      const drawn = await editor.drawExpressionArt(kind, layers);
      finish({ drawn });
      return drawn;
    } catch (cause) {
      finish({ error: messageOf(cause) });
      return undefined;
    }
  };

  return {
    layers,
    options,
    art,
    imageModel,
    busy: running || reads > 0 || ART.some((kind) => art[kind].drawing),
    reading: reads > 0,
    rigging,
    error,
    chooseLayers: async (files) => {
      const found = await read(() => editor.readLayers(files));
      if (!found) return;
      const { mouthSheet, closedEyes, ...chosen } = found;
      setLayers(chosen);
      forgetDrawn();
      const beside = { mouth_sheet: mouthSheet, closed_eyes: closedEyes };
      for (const kind of ART) {
        const picked = beside[kind];
        if (picked) change(kind, { source: "file", picked });
        else if (layers) {
          if (art[kind].source === "file") {
            change(kind, { source: optedOut.current.has(kind) ? "none" : "draw" });
          }
          change(kind, { picked: undefined });
        }
      }
    },
    choosePicture: async (name, file) => {
      const bytes = file && (await read(() => bytesOf(file)));
      if (file && !bytes) return;
      setLayers((held) => {
        if (!held) return held;
        const kept = held.artwork.filter(([attachment]) => attachment !== name);
        return { ...held, artwork: bytes ? [...kept, [name, bytes]] : kept };
      });
      forgetDrawn();
    },
    setOption: (name, on) => setOptions((all) => ({ ...all, [name]: on })),
    setArtSource: (kind, source) => {
      if (source === "none") optedOut.current.add(kind);
      else optedOut.current.delete(kind);
      change(kind, { source, error: undefined });
    },
    chooseArt: async (kind, file) => {
      const picked = await read(() => bytesOf(file));
      if (picked) change(kind, { picked, error: undefined });
    },
    drawArt,
    refreshImageModel,
    changeImageModel: async (to) => {
      const changing = lastModelChange.current.then(() =>
        attempt(() => editor.setImageModel(to)),
      );
      lastModelChange.current = changing;
      const changed = await changing;
      if (changed) setImageModel(changed);
      return changed !== undefined;
    },
    start: async () => {
      if (!layers) return undefined;
      setRunning(true);
      try {
        const pictures = await Promise.all(
          ART.map((kind) => {
            const { source, drawn, picked } = art[kind];
            if (source === "draw") return drawn ?? drawArt(kind);
            return source === "file" ? picked : undefined;
          }),
        );
        const missing = ART.some((kind, i) => art[kind].source !== "none" && !pictures[i]);
        if (missing) {
          setError("An expression picture is missing, so nothing was imported.");
          return undefined;
        }
        const [mouthSheet, closedEyes] = pictures;
        const full: Layers = {
          ...layers,
          ...(mouthSheet && { mouthSheet }),
          ...(closedEyes && { closedEyes }),
        };
        setRigging(true);
        return await attempt(() => editor.importLayers(full, options));
      } finally {
        setRigging(false);
        setRunning(false);
      }
    },
  };
}

async function bytesOf(file: File): Promise<Uint8Array> {
  return new Uint8Array(await file.arrayBuffer());
}

function messageOf(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}
