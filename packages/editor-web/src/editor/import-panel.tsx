import type { ExpressionArtKind, RigOptions } from "@catchlight/editor-core";
import { Icon, Modal, useEditor } from "../parts/index.js";
import type { ArtSource, LayerImport } from "../parts/index.js";
import { useEffect, useId, useRef, useState } from "react";

const STEPS: ReadonlyArray<[keyof RigOptions, string, string]> = [
  ["blush", "Separate blush", "Lets the blush fade in and out."],
  ["hair_shadow", "Hair shadow", "The front hair shades the face and moves with it."],
  ["clothing_shadows", "Clothing shadows", "Each garment shades what it overlaps."],
  ["tune_hair", "Tune hair motion", "Keeps hair from folding as it swings. Slower to import."],
];

const ART: ReadonlyArray<[ExpressionArtKind, string, string, string]> = [
  ["mouth_sheet", "Mouth shapes", "A sheet of nine mouths, for talking and expressions.", "mouth-sheet"],
  ["closed_eyes", "Closed eyes", "The same face with its eyes shut, for blinking.", "closed-eyes"],
];

const SOURCES: ReadonlyArray<[ArtSource, string]> = [
  ["none", "Off"],
  ["draw", "Draw with GPT"],
  ["file", "Use my image"],
];

export function ImportPanel({
  layerImport,
  onImport,
  onClose,
}: {
  layerImport: LayerImport;
  onImport: () => void;
  onClose: () => void;
}) {
  const { layers, options, art, busy, reading, rigging, error, refreshImageModel } = layerImport;
  const folder = useRef<HTMLInputElement>(null);
  useEffect(() => {
    void refreshImageModel();
  }, [refreshImageModel]);
  const attached = (name: string) => layers?.artwork.some(([held]) => held === name) ?? false;
  const images = layers?.artwork.filter(([name]) => name.startsWith("texture:")).length ?? 0;
  const draws = ART.filter(([kind]) => art[kind].source === "draw");
  const toDraw = draws.filter(([kind]) => !art[kind].drawn).length;
  const keyMissing = toDraw > 0 && layerImport.imageModel?.key === "missing";

  return (
    <Modal title="Import from layers" onClose={onClose} wide>
      <div data-catchlight-import="" aria-busy={busy}>
        <section>
          <h3>Layers</h3>
          <p data-catchlight-hint="">
            The layers See-through splits a character drawing into: its colour PSD, or its folder
            of PNGs with info.json.
          </p>
          <div data-catchlight-import-files="">
            <PickButton
              label={layers ? "Choose another PSD…" : "Choose PSD…"}
              accept=".psd"
              disabled={busy}
              onPick={(files) => void layerImport.chooseLayers(files)}
            />
            <button type="button" disabled={busy} onClick={() => folder.current?.click()}>
              <Icon name="group" width="14" height="14" />
              Choose folder…
            </button>
            <input
              ref={(input) => {
                folder.current = input;
                input?.setAttribute("webkitdirectory", "");
              }}
              type="file"
              multiple
              aria-label="Layer folder"
              data-catchlight-hidden-file=""
              onChange={(e) => {
                const files = Array.from(e.currentTarget.files ?? []);
                e.currentTarget.value = "";
                if (files.length > 0) void layerImport.chooseLayers(files);
              }}
            />
            {layers && (
              <span data-catchlight-import-chosen="">
                <Icon name="check" width="14" height="14" />
                {layers.title}
                {images > 0 && ` (${images} layers)`}
              </span>
            )}
          </div>
          {(["drawing", "head"] as const).map((name) => (
            <div key={name} data-catchlight-import-row="">
              <span>
                <strong>{name === "drawing" ? "Original drawing" : "Head cut-out"}</strong>
                <small>
                  {name === "drawing"
                    ? "Optional. Restores details the layers lost. Same size as the layers."
                    : "Optional. See-through's head.png, which helps restore the ears."}
                </small>
              </span>
              {attached(name) ? (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void layerImport.choosePicture(name, undefined)}
                >
                  Remove
                </button>
              ) : (
                <PickButton
                  label="Choose…"
                  name={name === "drawing" ? "Choose the original drawing" : "Choose the head cut-out"}
                  accept=".png"
                  disabled={busy || !layers}
                  onPick={([file]) => void layerImport.choosePicture(name, file)}
                />
              )}
            </div>
          ))}
        </section>

        <section>
          <h3>Rigging</h3>
          {STEPS.map(([name, label, detail]) => (
            <label key={name} data-catchlight-import-row="">
              <span>
                <strong>{label}</strong>
                <small>{detail}</small>
              </span>
              <input
                type="checkbox"
                checked={options[name]}
                disabled={busy}
                onChange={(e) => layerImport.setOption(name, e.currentTarget.checked)}
              />
            </label>
          ))}
        </section>

        <section>
          <h3>Expressions</h3>
          {ART.map(([kind, label, detail, file]) => (
            <ArtOption
              key={kind}
              layerImport={layerImport}
              kind={kind}
              label={label}
              detail={detail}
              file={file}
            />
          ))}
          {draws.length > 0 && <ImageModelSettings layerImport={layerImport} />}
        </section>

        {error && <p data-catchlight-import-error="" role="alert">{error}</p>}
        <div data-catchlight-dialog-actions="">
          <span data-catchlight-hint="" role="status">
            {rigging
              ? "Building the rig. This can take a minute, and the page may pause."
              : reading
                ? "Reading files."
              : busy
                ? "Drawing. Each picture can take a few minutes; you can close this panel."
                : keyMissing
                  ? "Save an OpenAI API key to draw, or turn drawing off."
                  : toDraw > 0 &&
                    `Draws ${toDraw} ${toDraw === 1 ? "picture" : "pictures"} first. OpenAI charges for each.`}
          </span>
          <button
            type="button"
            data-primary=""
            disabled={!layers || busy || keyMissing}
            onClick={onImport}
          >
            {rigging ? "Building…" : reading ? "Reading…" : busy ? "Drawing…" : "Import"}
          </button>
        </div>
      </div>
    </Modal>
  );
}

function ArtOption({
  layerImport,
  kind,
  label,
  detail,
  file,
}: {
  layerImport: LayerImport;
  kind: ExpressionArtKind;
  label: string;
  detail: string;
  file: string;
}) {
  const id = useId();
  const { layers, art, busy, reading, rigging, imageModel } = layerImport;
  const { source, drawn, picked, drawing, error } = art[kind];
  const picture = source === "draw" ? drawn : source === "file" ? picked : undefined;
  const ready = layers && !reading && !rigging && !drawing && imageModel && imageModel.key !== "missing";
  return (
    <div data-catchlight-import-art="" role="group" aria-labelledby={id}>
      <div data-catchlight-import-row="">
        <span>
          <strong id={id}>{label}</strong>
          <small>{detail}</small>
        </span>
        <select
          aria-label={label}
          value={source}
          disabled={busy}
          onChange={(e) => layerImport.setArtSource(kind, e.currentTarget.value as ArtSource)}
        >
          {SOURCES.map(([value, name]) => (
            <option key={value} value={value}>
              {name}
            </option>
          ))}
        </select>
      </div>
      {source !== "none" && (
        <div data-catchlight-import-picture="">
          {picture && <Picture bytes={picture} label={label} file={file} />}
          {source === "draw" ? (
            <button
              type="button"
              disabled={!ready}
              onClick={() => void layerImport.drawArt(kind)}
            >
              <Icon name="spark" width="14" height="14" />
              {drawing ? "Drawing…" : drawn ? "Draw again" : "Draw now"}
            </button>
          ) : (
            <PickButton
              label={picked ? "Choose another…" : "Choose image…"}
              name={`Choose the ${label.toLowerCase()} image`}
              accept=".png,.jpg,.jpeg"
              disabled={busy}
              onPick={([image]) => image && void layerImport.chooseArt(kind, image)}
            />
          )}
        </div>
      )}
      {error && <p data-catchlight-import-error="" role="alert">{error}</p>}
    </div>
  );
}

function ImageModelSettings({ layerImport }: { layerImport: LayerImport }) {
  const editor = useEditor();
  const { imageModel, busy, changeImageModel } = layerImport;
  const key = useRef<HTMLInputElement>(null);
  const [model, setModel] = useState<string>();
  if (!imageModel) return null;
  const place = editor.backendKind() === "in-tab"
    ? "in this browser. It is sent only to OpenAI"
    : "in your user settings on the computer running the editor. It is sent only to its OpenAI service";
  return (
    <div data-catchlight-import-model="">
      <label data-catchlight-form-label="">
        OpenAI image model
        <input
          value={model ?? imageModel.model}
          disabled={busy}
          spellCheck={false}
          onChange={(e) => setModel(e.currentTarget.value)}
          onBlur={() => {
            if (model !== undefined && model !== imageModel.model) void changeImageModel({ model });
            setModel(undefined);
          }}
        />
      </label>
      {imageModel.key === "environment" ? (
        <p data-catchlight-hint="">Using the API key in OPENAI_API_KEY.</p>
      ) : imageModel.key === "saved" ? (
        <div data-catchlight-import-row="">
          <span>
            <strong>OpenAI API key saved</strong>
            <small>Kept {place}.</small>
          </span>
          <button
            type="button"
            disabled={busy}
            onClick={() => void changeImageModel({ removeKey: true })}
          >
            Remove
          </button>
        </div>
      ) : (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (key.current) void changeImageModel({ key: key.current.value });
          }}
        >
          <label data-catchlight-form-label="">
            OpenAI API key
            <input
              ref={key}
              type="password"
              autoComplete="off"
              required
              disabled={busy}
            />
          </label>
          <button type="submit" disabled={busy}>
            Save key
          </button>
          <small>Kept {place}.</small>
        </form>
      )}
    </div>
  );
}

function PickButton({
  label,
  name = label,
  accept,
  disabled,
  onPick,
}: {
  label: string;
  name?: string;
  accept: string;
  disabled: boolean;
  onPick: (files: File[]) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <button
        type="button"
        aria-label={name}
        disabled={disabled}
        onClick={() => input.current?.click()}
      >
        <Icon name="upload" width="14" height="14" />
        {label}
      </button>
      <input
        ref={input}
        type="file"
        accept={accept}
        tabIndex={-1}
        aria-hidden="true"
        data-catchlight-hidden-file=""
        onChange={(e) => {
          const files = Array.from(e.currentTarget.files ?? []);
          e.currentTarget.value = "";
          if (files.length > 0) onPick(files);
        }}
      />
    </>
  );
}

function Picture({ bytes, label, file }: { bytes: Uint8Array; label: string; file: string }) {
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    const made = URL.createObjectURL(new Blob([bytes as Uint8Array<ArrayBuffer>]));
    setUrl(made);
    return () => URL.revokeObjectURL(made);
  }, [bytes]);
  if (!url) return null;
  return (
    <>
      <img src={url} alt={label} />
      <a href={url} download={`${file}.png`}>
        Save image
      </a>
    </>
  );
}
