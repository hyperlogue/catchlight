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
import { useCallback, useEffect, useState } from "react";

import { useEditor } from "./editor-context.js";

export type ArtSource = "none" | "draw" | "file";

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
  readonly art: Readonly<Record<ExpressionArtKind, ArtChoice>>;
  readonly imageModel: ImageModel | undefined;
  /** An import is running, or one of its pictures is being drawn. */
  readonly busy: boolean;
  readonly rigging: boolean;
  readonly error: string | undefined;
  chooseLayers(files: readonly File[]): Promise<void>;
  /** The drawing or the head cut-out that goes with the layers. */
  choosePicture(name: "drawing" | "head", file: File | undefined): Promise<void>;
  setOption(name: keyof RigOptions, on: boolean): void;
  setArtSource(art: ExpressionArtKind, source: ArtSource): void;
  chooseArt(art: ExpressionArtKind, file: File): Promise<void>;
  drawArt(art: ExpressionArtKind): Promise<Uint8Array | undefined>;
  refreshImageModel(): Promise<void>;
  changeImageModel(change: ImageModelChange): Promise<boolean>;
  /** Draws what is still missing, then rigs; nothing is rigged if a drawing fails. */
  start(): Promise<Session | undefined>;
}

const ART: readonly ExpressionArtKind[] = ["mouth_sheet", "closed_eyes"];
const NO_ART: ArtChoice = { source: "none", drawing: false };

export function useLayerImport(): LayerImport {
  const editor = useEditor();
  const [layers, setLayers] = useState<Layers>();
  const [options, setOptions] = useState<RigOptions>({
    blush: true,
    hair_shadow: true,
    clothing_shadows: true,
    tune_hair: true,
  });
  const [art, setArt] = useState<Record<ExpressionArtKind, ArtChoice>>({
    mouth_sheet: NO_ART,
    closed_eyes: NO_ART,
  });
  const [imageModel, setImageModel] = useState<ImageModel>();
  const [running, setRunning] = useState(false);
  const [rigging, setRigging] = useState(false);
  const [error, setError] = useState<string>();

  const change = (kind: ExpressionArtKind, to: Partial<ArtChoice>) =>
    setArt((all) => ({ ...all, [kind]: { ...all[kind], ...to } }));
  const forgetDrawn = () => {
    for (const kind of ART) change(kind, { drawn: undefined, error: undefined });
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

  const refreshImageModel = useCallback(
    () =>
      editor.imageModel().then(setImageModel, (cause: unknown) => setError(messageOf(cause))),
    [editor],
  );
  useEffect(() => {
    setLayers(undefined);
    setArt({ mouth_sheet: NO_ART, closed_eyes: NO_ART });
    setImageModel(undefined);
    setError(undefined);
  }, [editor]);

  const drawArt = async (kind: ExpressionArtKind): Promise<Uint8Array | undefined> => {
    if (!layers) return undefined;
    change(kind, { drawing: true, error: undefined });
    try {
      const drawn = await editor.drawExpressionArt(kind, layers);
      change(kind, { drawn });
      return drawn;
    } catch (cause) {
      change(kind, { error: messageOf(cause) });
      return undefined;
    } finally {
      change(kind, { drawing: false });
    }
  };

  return {
    layers,
    options,
    art,
    imageModel,
    busy: running || ART.some((kind) => art[kind].drawing),
    rigging,
    error,
    chooseLayers: async (files) => {
      const found = await attempt(() => editor.readLayers(files));
      if (!found) return;
      const { mouthSheet, closedEyes, ...artwork } = found;
      setLayers(artwork);
      forgetDrawn();
      if (mouthSheet) change("mouth_sheet", { source: "file", picked: mouthSheet });
      if (closedEyes) change("closed_eyes", { source: "file", picked: closedEyes });
    },
    choosePicture: async (name, file) => {
      const bytes = file && (await attempt(() => bytesOf(file)));
      if (file && !bytes) return;
      setLayers((held) => {
        if (!held) return held;
        const artwork = held.artwork.filter(([attachment]) => attachment !== name);
        return { ...held, artwork: bytes ? [...artwork, [name, bytes]] : artwork };
      });
      forgetDrawn();
    },
    setOption: (name, on) => setOptions((all) => ({ ...all, [name]: on })),
    setArtSource: (kind, source) => change(kind, { source, error: undefined }),
    chooseArt: async (kind, file) => {
      const picked = await attempt(() => bytesOf(file));
      if (picked) change(kind, { picked, error: undefined });
    },
    drawArt,
    refreshImageModel,
    changeImageModel: async (to) => {
      const changed = await attempt(() => editor.setImageModel(to));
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
