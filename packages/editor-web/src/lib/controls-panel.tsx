import type {
  ControlMappingInfo,
  LandmarkInfo,
  NodeId,
  ParamInfo,
  Session,
  TravelUnit,
  TreeNode,
  ZoneInfo,
} from "@catchlight/editor-core";
import { useMemo, useState } from "react";

import type { ErrorHandler } from "./authoring.js";
import { EmptyState, IconButton, NumberField, round } from "./controls.js";
import {
  ExtensionWarnings,
  HUMANOID,
  NonstandardDialog,
  UnreadNotice,
  WarningMark,
  useExtensionWarnings,
  useHumanoid,
  useOfficialCommand,
  useLiveInputs,
  warningsOn,
} from "./official.js";
import { useNodeInfo, useParams, useTree } from "./replica.js";

/** Headings in order, each with the name prefixes it collects. */
export const CONTROL_GROUPS: readonly (readonly [string, readonly string[]])[] = [
  ["Head", ["head_"]],
  ["Body", ["body_", "leg_", "knee_", "ankle_"]],
  ["Arms", ["shoulder_", "elbow_", "wrist_"]],
  ["Eyes", ["eye_"]],
  ["Brows", ["brow_"]],
  ["Cheeks", ["cheek_", "blush"]],
  ["Mouth", ["mouth_", "teeth_", "lip_", "tongue_"]],
];

export interface ControlEntry {
  name: string;
  /** Runs 0..1 rather than -1..1. */
  oneSided: boolean;
  standard: boolean;
  mapping: ControlMappingInfo | undefined;
}

/**
 * The standard controls under their headings, in the standard's order, then
 * any mapped control outside the standard under Other.
 */
export function groupControls(
  controls: readonly { name: string; one_sided: boolean }[],
  mappings: readonly ControlMappingInfo[],
): { title: string; entries: ControlEntry[] }[] {
  const mapped = new Map(mappings.map((m) => [m.control, m]));
  const groups = CONTROL_GROUPS.map(([title]) => ({ title, entries: [] as ControlEntry[] }));
  const other: ControlEntry[] = [];
  for (const control of controls) {
    const entry = {
      name: control.name,
      oneSided: control.one_sided,
      standard: true,
      mapping: mapped.get(control.name),
    };
    const at = CONTROL_GROUPS.findIndex(([, prefixes]) =>
      prefixes.some((p) => control.name.startsWith(p)),
    );
    (at < 0 ? other : groups[at]!.entries).push(entry);
  }
  const standard = new Set(controls.map((c) => c.name));
  for (const m of mappings)
    if (!standard.has(m.control))
      other.push({ name: m.control, oneSided: false, standard: false, mapping: m });
  return [...groups, { title: "Other", entries: other }].filter((g) => g.entries.length);
}

/**
 * The humanoid controls: map each onto a param and try it live. A live value is
 * per tab and authors nothing; mapping is an edit. Below them, the zones and
 * landmarks a camera frames: each marked from `selected`, the node selected in
 * the editor.
 */
export function ControlsPanel({
  session,
  onError,
  selected,
  onSelectNode,
}: {
  session: Session;
  onError: ErrorHandler;
  selected?: NodeId | undefined;
  onSelectNode?: (node: NodeId) => void;
}) {
  const read = useHumanoid(session);
  const { warnings, params: warned } = useExtensionWarnings(session, HUMANOID);
  const params = useParams(session);
  const inputs = useLiveInputs(session);
  const command = useOfficialCommand(session, onError);
  const [mappedOnly, setMappedOnly] = useState(false);
  // Names outside the standard the person chose to keep, sent as such from then on.
  const [kept, setKept] = useState<ReadonlySet<string>>(new Set());
  const tree = useTree(session);
  const names = useMemo(() => nodeNames(tree), [tree]);
  if (read.unread !== undefined)
    return (
      <div data-catchlight-controls-panel="">
        <UnreadNotice what="humanoid control mappings" why={read.unread} />
      </div>
    );
  const groups = groupControls(read.body.controls, read.body.mappings);
  const total = groups.reduce((n, g) => n + g.entries.length, 0);
  const showing = groups
    .map((g) => ({ ...g, entries: g.entries.filter((e) => !mappedOnly || e.mapping) }))
    .filter((g) => g.entries.length);
  const units = new Map(read.body.controls.map((c) => [c.name, c.travel_unit]));
  const map = (control: string, param: string, range?: MappedRange) =>
    void command.run({
      cmd: "humanoid_map",
      control,
      param,
      ...range,
      nonstandard: kept.has(control),
    });
  return (
    <div data-catchlight-controls-panel="">
      <div data-catchlight-panel-tools="">
        <label data-catchlight-toggle="">
          <input
            type="checkbox"
            checked={mappedOnly}
            onChange={(e) => setMappedOnly(e.currentTarget.checked)}
          />
          Mapped only
        </label>
        <span data-catchlight-control-count="" role="status">
          {read.body.mappings.length} of {total} mapped
        </span>
      </div>
      <ExtensionWarnings warnings={warnings} />
      <div data-catchlight-control-cards="" aria-busy={command.busy || undefined}>
        {showing.map((group) => (
          <section key={group.title} data-catchlight-control-group="" aria-label={group.title}>
            <h3>{group.title}</h3>
            {group.entries.map((entry) => (
              <ControlCard
                key={entry.name}
                session={session}
                entry={entry}
                params={params}
                value={inputs.controls[entry.name]}
                warnings={entry.mapping ? warningsOn(warned, [entry.mapping.param]) : []}
                unit={units.get(entry.name) ?? undefined}
                onMap={(param, range) => map(entry.name, param, range)}
                onUnmap={() => void command.run({ cmd: "humanoid_unmap", control: entry.name })}
              />
            ))}
          </section>
        ))}
      </div>
      {mappedOnly && !showing.length && (
        <EmptyState icon="link" title="No controls mapped yet">
          Pick a param for a control to map it, or show every control to see what is left.
        </EmptyState>
      )}
      <ZoneMarks
        key={`zones ${session.id}`}
        standard={read.body.standard_zones}
        zones={read.body.zones}
        names={names}
        selected={selected}
        busy={command.busy}
        onMark={(zone, nodes) =>
          void command.run({
            cmd: "humanoid_mark_zone",
            zone,
            nodes,
            nonstandard: kept.has(`zone ${zone}`),
          })
        }
        onUnmark={(zone) => void command.run({ cmd: "humanoid_unmark_zone", zone })}
        {...(onSelectNode ? { onSelectNode } : {})}
      />
      <LandmarkMarks
        key={`landmarks ${session.id}`}
        session={session}
        standard={read.body.standard_landmarks}
        landmarks={read.body.landmarks}
        names={names}
        selected={selected}
        busy={command.busy}
        onMark={(landmark, part, vertex) =>
          void command.run({
            cmd: "humanoid_mark_landmark",
            landmark,
            part,
            vertex,
            nonstandard: kept.has(`landmark ${landmark}`),
          })
        }
        onUnmark={(landmark) => void command.run({ cmd: "humanoid_unmark_landmark", landmark })}
        {...(onSelectNode ? { onSelectNode } : {})}
      />
      <NonstandardDialog
        asking={command.asking}
        onCancel={command.dismiss}
        onKeep={() => {
          const asked = command.asking?.command;
          const name =
            asked?.cmd === "humanoid_map"
              ? asked.control
              : asked?.cmd === "humanoid_mark_zone"
                ? `zone ${asked.zone}`
                : asked?.cmd === "humanoid_mark_landmark"
                  ? `landmark ${asked.landmark}`
                  : undefined;
          if (name !== undefined) setKept((k) => new Set([...k, name]));
          command.keep();
        }}
      />
    </div>
  );
}

/** What a mapping says besides its param; what is left out the host fills in. */
interface MappedRange {
  stops: [number, number, number];
  travel?: [number, number];
}

const TRAVEL_UNITS: Record<TravelUnit, string> = {
  degrees: "degrees",
  face_heights: "face heights",
};

function ControlCard({
  session,
  entry,
  params,
  value,
  warnings,
  unit,
  onMap,
  onUnmap,
}: {
  session: Session;
  entry: ControlEntry;
  params: ParamInfo[];
  value: number | undefined;
  warnings: string[];
  unit: TravelUnit | undefined;
  onMap: (param: string, range?: MappedRange) => void;
  onUnmap: () => void;
}) {
  const { name, mapping, oneSided } = entry;
  const stops = mapping?.stops;
  const missing = mapping && !params.some((p) => p.id === mapping.param);
  const setStop = (index: number, to: number) => {
    if (!mapping || !stops) return;
    const next: [number, number, number] = [...stops];
    next[index] = to;
    onMap(mapping.param, { stops: next });
  };
  const travel = mapping?.travel;
  const setTravel = (index: number, to: number) => {
    if (!mapping || !stops || !travel) return;
    const next: [number, number] = [...travel];
    next[index] = to;
    onMap(mapping.param, { stops, travel: next });
  };
  return (
    <div
      data-catchlight-control-card=""
      data-control={name}
      data-mapped={mapping ? "" : undefined}
      data-live={value !== undefined ? "" : undefined}
      data-nonstandard={entry.standard ? undefined : ""}
      data-warned={warnings.length ? "" : undefined}
    >
      <div data-catchlight-control-head="">
        <span data-catchlight-control-name="" title={name}>
          {name}
        </span>
        <WarningMark warnings={warnings} />
        <select
          aria-label={`${name} param`}
          value={mapping?.param ?? ""}
          onChange={(e) => {
            const param = e.currentTarget.value;
            if (!param) onUnmap();
            else onMap(param);
          }}
        >
          <option value="">Unmapped</option>
          {missing && <option value={mapping.param}>{mapping.param} (removed)</option>}
          {params.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
      </div>
      <div data-catchlight-control-value-row="">
        <input
          type="range"
          data-catchlight-control-slider=""
          aria-label={`${name} live input`}
          min={oneSided ? 0 : -1}
          max={1}
          step={0.01}
          value={value ?? 0}
          disabled={!mapping}
          onInput={(e) => session.setControl(name, Number(e.currentTarget.value))}
          onChange={noop}
        />
        <output data-catchlight-control-value="" aria-label={`${name} live value`}>
          {value === undefined ? "–" : round(value).toFixed(2)}
        </output>
        <IconButton
          icon="close"
          label={`Clear ${name} live value`}
          disabled={value === undefined}
          onClick={() => session.setControl(name, undefined)}
        />
      </div>
      {stops && (
        <div data-catchlight-control-stops="">
          {(["−1", "0", "+1"] as const).map((at, i) => (
            <NumberField
              key={at}
              label={`${name} stop at ${at}`}
              prefix={at}
              value={stops[i]!}
              onCommit={(v) => setStop(i, v)}
            />
          ))}
        </div>
      )}
      {travel && unit && (
        <div data-catchlight-control-travel="">
          {(["−1 moves", "+1 moves"] as const).map((at, i) => (
            <NumberField
              key={at}
              label={`${name}: ${at}, in ${TRAVEL_UNITS[unit]}`}
              prefix={at}
              value={travel[i]!}
              onCommit={(v) => setTravel(i, v)}
            />
          ))}
        </div>
      )}
    </div>
  );
}

/** `full_body` reads as "Full body". */
export function nameLabel(name: string): string {
  const words = name.replaceAll("_", " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

function nodeNames(tree: TreeNode): Map<NodeId, string> {
  const names = new Map<NodeId, string>();
  const visit = (node: TreeNode) => {
    names.set(node.id, node.name);
    node.children.forEach(visit);
  };
  visit(tree);
  return names;
}

/** The keys to show: the standard ones, any other marked, then those added here. */
function useKeyRows(standard: readonly string[], marked: readonly string[]) {
  const [added, setAdded] = useState<readonly string[]>([]);
  return {
    keys: [...new Set([...standard, ...marked, ...added])],
    add: (key: string) => setAdded((a) => [...a, key]),
    drop: (key: string) => setAdded((a) => a.filter((k) => k !== key)),
    added: (key: string) => added.includes(key),
  };
}

/** Adds a row for a key; nothing is marked, or checked, until the row is set. */
function AddKey({
  what,
  example,
  shown,
  onAdd,
}: {
  what: string;
  example: string;
  shown: readonly string[];
  onAdd: (key: string) => void;
}) {
  const [typed, setTyped] = useState("");
  const key = typed.trim();
  return (
    <form
      data-catchlight-add-key=""
      onSubmit={(e) => {
        e.preventDefault();
        if (!key || shown.includes(key)) return;
        onAdd(key);
        setTyped("");
      }}
    >
      <input
        type="text"
        aria-label={`Custom ${what} key`}
        placeholder={example}
        title={`A key of your own has a dot, such as ${example}`}
        autoCapitalize="none"
        spellCheck={false}
        value={typed}
        onChange={(e) => setTyped(e.currentTarget.value)}
      />
      <button type="submit" disabled={!key || shown.includes(key)}>
        Add {what}
      </button>
    </form>
  );
}

/**
 * The standard zones, then any other, each with the nodes it is marked as.
 * Use selection replaces it with the selected node; Add extends it.
 */
function ZoneMarks({
  standard,
  zones,
  names,
  selected,
  busy,
  onMark,
  onUnmark,
  onSelectNode,
}: {
  standard: readonly string[];
  zones: readonly ZoneInfo[];
  names: ReadonlyMap<NodeId, string>;
  selected: NodeId | undefined;
  busy: boolean;
  onMark: (zone: string, nodes: NodeId[]) => void;
  onUnmark: (zone: string) => void;
  onSelectNode?: (node: NodeId) => void;
}) {
  const marked = new Map(zones.map((z) => [z.zone, z.nodes]));
  const rows = useKeyRows(standard, [...marked.keys()]);
  const pick = selected !== undefined && names.has(selected) ? selected : undefined;
  return (
    <section data-catchlight-zones="" aria-label="Zones" aria-busy={busy || undefined}>
      <header>
        <h3>Zones</h3>
      </header>
      <p data-catchlight-hint="">
        A zone covers every part at or under its nodes, for a camera to frame. An unmarked full
        body is every part.
      </p>
      {rows.keys.map((name) => {
        const nodes = marked.get(name);
        const label = standard.includes(name) ? nameLabel(name) : name;
        return (
          <div
            key={name}
            data-catchlight-body-mark=""
            data-zone={name}
            data-marked={nodes ? "" : undefined}
            data-nonstandard={standard.includes(name) ? undefined : ""}
          >
            <span data-catchlight-body-mark-name="">{label}</span>
            <span data-catchlight-body-mark-nodes="">
              {nodes ? (
                nodes.map((node) => (
                  <NodeChip
                    key={node}
                    node={node}
                    names={names}
                    selected={selected}
                    {...(onSelectNode ? { onSelectNode } : {})}
                  />
                ))
              ) : (
                <span data-catchlight-body-mark-unmarked="">
                  {name === "full_body" ? "Every part" : "Not marked"}
                </span>
              )}
            </span>
            <button
              type="button"
              aria-label={`Set ${label} to the selected node`}
              title={pick ? `Mark ${label} as ${names.get(pick)}` : "Select a node to mark it"}
              disabled={!pick}
              onClick={() => pick && onMark(name, [pick])}
            >
              Use selection
            </button>
            <button
              type="button"
              aria-label={`Add the selected node to ${label}`}
              disabled={!pick || !nodes || nodes.includes(pick)}
              onClick={() => pick && nodes && onMark(name, [...nodes, pick])}
            >
              Add
            </button>
            <IconButton
              icon="close"
              label={`Clear ${label}`}
              disabled={!nodes && !rows.added(name)}
              onClick={() => {
                rows.drop(name);
                if (nodes) onUnmark(name);
              }}
            />
          </div>
        );
      })}
      <AddKey what="zone" example="mystudio.tail" shown={rows.keys} onAdd={rows.add} />
    </section>
  );
}

/**
 * The standard landmarks, then any other, each with the part and
 * vertex it is pinned to. A landmark is set on the selected part at the
 * vertex index typed beside it.
 */
function LandmarkMarks({
  session,
  standard,
  landmarks,
  names,
  selected,
  busy,
  onMark,
  onUnmark,
  onSelectNode,
}: {
  session: Session;
  standard: readonly string[];
  landmarks: readonly LandmarkInfo[];
  names: ReadonlyMap<NodeId, string>;
  selected: NodeId | undefined;
  busy: boolean;
  onMark: (landmark: string, part: NodeId, vertex: number) => void;
  onUnmark: (landmark: string) => void;
  onSelectNode?: (node: NodeId) => void;
}) {
  const info = useNodeInfo(session, selected);
  const part = info?.kind === "part" ? info : undefined;
  const marked = new Map(landmarks.map((l) => [l.landmark, l]));
  const rows = useKeyRows(standard, [...marked.keys()]);
  return (
    <section data-catchlight-landmarks="" aria-label="Landmarks" aria-busy={busy || undefined}>
      <header>
        <h3>Landmarks</h3>
      </header>
      <p data-catchlight-hint="">
        A landmark is a vertex of a part, so it moves with the art. Select a part and type the
        vertex index to set one.
      </p>
      {rows.keys.map((name) => (
        <LandmarkRow
          key={name}
          name={name}
          standard={standard.includes(name)}
          mark={marked.get(name)}
          added={rows.added(name)}
          names={names}
          selected={selected}
          part={part ? { id: part.id, vertices: part.vertex_count ?? 0 } : undefined}
          onMark={(at, vertex) => onMark(name, at, vertex)}
          onClear={() => {
            rows.drop(name);
            if (marked.has(name)) onUnmark(name);
          }}
          {...(onSelectNode ? { onSelectNode } : {})}
        />
      ))}
      <AddKey what="landmark" example="mystudio.tail_tip" shown={rows.keys} onAdd={rows.add} />
    </section>
  );
}

function LandmarkRow({
  name,
  standard,
  mark,
  added,
  names,
  selected,
  part,
  onMark,
  onClear,
  onSelectNode,
}: {
  name: string;
  standard: boolean;
  mark: LandmarkInfo | undefined;
  /** Whether the row was added here, so clearing removes it. */
  added: boolean;
  names: ReadonlyMap<NodeId, string>;
  selected: NodeId | undefined;
  /** The selected node when it is a part. */
  part: { id: NodeId; vertices: number } | undefined;
  onMark: (part: NodeId, vertex: number) => void;
  onClear: () => void;
  onSelectNode?: (node: NodeId) => void;
}) {
  const label = standard ? nameLabel(name) : name;
  const slot = mark?.slot ?? undefined;
  const [typed, setTyped] = useState("");
  const vertex = typed.trim() === "" ? NaN : Number(typed);
  const valid = !!part && Number.isInteger(vertex) && vertex >= 0 && vertex < part.vertices;
  return (
    <div
      data-catchlight-body-mark=""
      data-landmark={name}
      data-marked={mark ? "" : undefined}
      data-nonstandard={standard ? undefined : ""}
    >
      <span data-catchlight-body-mark-name="">{label}</span>
      <span data-catchlight-body-mark-nodes="">
        {slot ? (
          <>
            <NodeChip
              node={slot.part}
              names={names}
              selected={selected}
              {...(onSelectNode ? { onSelectNode } : {})}
            />
            <span data-catchlight-landmark-vertex="" title={slot.slot}>
              {slot.vertex == null ? "slot empty" : `vertex ${slot.vertex}`}
            </span>
          </>
        ) : (
          <span data-catchlight-body-mark-unmarked="">{mark ? "Slot removed" : "Not marked"}</span>
        )}
      </span>
      <input
        type="number"
        data-catchlight-landmark-vertex-input=""
        aria-label={`${label} vertex index`}
        placeholder="vertex"
        min={0}
        max={part ? Math.max(part.vertices - 1, 0) : undefined}
        step={1}
        value={typed}
        disabled={!part}
        onChange={(e) => setTyped(e.currentTarget.value)}
      />
      <button
        type="button"
        aria-label={`Set ${label} on the selected part`}
        title={
          !part
            ? "Select a part to pin it to"
            : valid
              ? `Pin ${label} to vertex ${vertex} of ${names.get(part.id) ?? part.id}`
              : `Type a vertex index from 0 to ${part.vertices - 1}`
        }
        disabled={!valid}
        onClick={() => part && valid && onMark(part.id, vertex)}
      >
        Set
      </button>
      <IconButton icon="close" label={`Clear ${label}`} disabled={!mark && !added} onClick={onClear} />
    </div>
  );
}

function NodeChip({
  node,
  names,
  selected,
  onSelectNode,
}: {
  node: NodeId;
  names: ReadonlyMap<NodeId, string>;
  selected: NodeId | undefined;
  onSelectNode?: (node: NodeId) => void;
}) {
  return (
    <button
      type="button"
      data-catchlight-body-mark-node=""
      data-selected={node === selected ? "" : undefined}
      title={node}
      disabled={!onSelectNode}
      onClick={() => onSelectNode?.(node)}
    >
      {names.get(node) ?? node}
    </button>
  );
}

// React requires a controlled input's `onChange`; the native input event is
// handled once, through `onInput`.
function noop(): void {}
