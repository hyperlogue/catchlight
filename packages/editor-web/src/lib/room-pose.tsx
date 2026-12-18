/**
 * The room's Pose instrument: posing by hand for a quick look. The standard
 * controls come first, then expressions and visemes; every raw param waits
 * under "All". It changes the pose and the live inputs, never the model.
 */

import type { Session } from "@catchlight/editor-core";
import { useState } from "react";

import { groupControls } from "./controls-panel.js";
import { useExpressions, useHumanoid, useLiveInputs } from "./official.js";
import { useResetPose } from "./pose.js";
import { useParams } from "./replica.js";

interface Row {
  key: string;
  label: string;
  value: number | undefined;
  min: number;
  max: number;
  set: (value: number | undefined) => void;
}

function PoseRow({ row }: { row: Row }) {
  const value = row.value ?? 0;
  return (
    <label data-catchlight-pose-row="" data-set={row.value === undefined ? undefined : ""}>
      <span>{row.label}</span>
      <input
        type="range"
        min={row.min}
        max={row.max}
        step={0.01}
        value={value}
        aria-label={row.label}
        onChange={(e) => row.set(e.currentTarget.valueAsNumber)}
      />
      <output>{value.toFixed(2)}</output>
      {row.value !== undefined && (
        <button type="button" aria-label={`Clear ${row.label}`} onClick={() => row.set(undefined)}>
          ×
        </button>
      )}
    </label>
  );
}

function Section({ title, rows, empty }: { title: string; rows: Row[]; empty: string }) {
  return (
    <section data-catchlight-pose-section="" aria-label={title}>
      <h3>{title}</h3>
      {rows.length ? rows.map((row) => <PoseRow key={row.key} row={row} />) : <p data-catchlight-pose-empty="">{empty}</p>}
    </section>
  );
}

/** `sessions` are posed together, as both sides of a compare with the pose linked. */
export function PoseDock({ session, sessions = [session] }: { session: Session; sessions?: Session[] }) {
  const humanoid = useHumanoid(session);
  const expressions = useExpressions(session);
  const inputs = useLiveInputs(session);
  const params = useParams(session);
  const reset = useResetPose(session);
  const [all, setAll] = useState(false);
  const each = (pose: (s: Session) => void) => {
    for (const s of sessions) pose(s);
  };

  const controls: Row[] = humanoid.body
    ? groupControls(humanoid.body.controls, humanoid.body.mappings).flatMap((group) =>
        group.entries
          .filter((entry) => entry.mapping)
          .map((entry) => ({
            key: entry.name,
            label: entry.name,
            value: inputs.controls[entry.name],
            min: entry.oneSided ? 0 : -1,
            max: 1,
            set: (value: number | undefined) => each((s) => s.setControl(entry.name, value)),
          })),
      )
    : [];
  const members = expressions.body;
  const weights = (group: "expression" | "viseme"): Row[] =>
    (group === "expression" ? (members?.expressions ?? []) : (members?.visemes ?? [])).map((m) => ({
      key: m.name,
      label: m.name,
      value: (group === "expression" ? inputs.expressions : inputs.visemes)[m.name],
      min: 0,
      max: 1,
      set: (value: number | undefined) =>
        each((s) =>
          group === "expression" ? s.setExpressionWeight(m.name, value) : s.setVisemeWeight(m.name, value),
        ),
    }));
  return (
    <div data-catchlight-pose-dock="">
      <div data-catchlight-panel-tools="">
        <button type="button" onClick={() => each((s) => (s === session ? reset() : s.clearInputs()))}>
          Reset pose
        </button>
      </div>
      <Section title="Controls" rows={controls} empty="No standard controls are mapped on this model yet." />
      <Section title="Expressions" rows={weights("expression")} empty="This model has no expressions yet." />
      <Section title="Visemes" rows={weights("viseme")} empty="This model has no visemes yet." />
      <section data-catchlight-pose-section="" aria-label="All">
        <h3>
          All
          <button type="button" aria-expanded={all} onClick={() => setAll(!all)}>
            {all ? "Hide" : "Show every param"}
          </button>
        </h3>
        {all &&
          (params.length ? (
            params.map((p) => (
              <PoseRow
                key={p.id}
                row={{
                  key: p.id,
                  label: p.name,
                  value: session.paramValue(p.id) ?? p.default,
                  min: p.min,
                  max: p.max,
                  set: (value) => each((s) => s.setParam(p.id, value ?? p.default)),
                }}
              />
            ))
          ) : (
            <p data-catchlight-pose-empty="">This model has no params.</p>
          ))}
      </section>
    </div>
  );
}
