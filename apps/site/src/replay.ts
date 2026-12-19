/**
 * A recorded authoring session, replayed on the editor in this tab: the
 * commands an agent and a person sent a real editor, in order, sent again
 * here a beat at a time. `scripts/review-session.py` recorded and exported
 * it; nothing in it is written by hand.
 */

import type { Command, EditStamp, ResponseBody } from "@catchlight/editor-core";

export type Who = "agent" | "person";

export interface Recorded {
  who: Who;
  /** Seconds into the session. */
  at: number;
  /** As sent, without its session. */
  command: { cmd: string } & Record<string, unknown>;
  stamp?: EditStamp;
  /** The Ids its reply handed out, where they lay in it. */
  ids?: unknown;
  /** A write only a native editor runs: told, not sent. */
  replay?: false;
  /** What it found, for one not sent. */
  found?: string;
}

export interface Recording {
  model: string;
  events: Recorded[];
}

/** What the room shows once a beat's commands are in, by recorded Ids. */
export type Focus =
  | { kind: "play"; clip: number }
  | { kind: "option"; comment: number; version: number }
  /** `compare`: the comment names a version to compare with, so the room compares. */
  | { kind: "place"; thread: number; comment: number; compare: boolean }
  | { kind: "none" };

type Kind =
  | "brief"
  | "save"
  | "clips"
  | "replays"
  | "check"
  | "edit"
  | "restore"
  | "present"
  | "question"
  | "answer"
  | "read"
  | "comment"
  | "pick"
  | "send"
  | "accept"
  | "other";

export interface Beat {
  who: Who;
  kind: Kind;
  events: Recorded[];
  /** The agent's activity line while it worked toward this beat. */
  activity?: string;
  focus: Focus;
}

/** Names the host knows, for captions. */
export interface Names {
  clip(recorded: number): string | undefined;
  part(node: string): string | undefined;
}

const AGENT_READS = new Set(["review_fetch", "review_ack", "review_claim", "review_release"]);
/** Kinds whose neighbours of the same kind and note are one beat. */
const RUNS = new Set<Kind>(["edit", "replays", "read", "clips", "check"]);

interface Place {
  moment?: { clip: number; from: number; to?: number | null } | null;
  spot?: { parts?: string[] } | null;
  compare?: number | null;
}

function kindOf({ who, command }: Recorded): Kind {
  const cmd = command.cmd;
  const options = (command.options as number[] | undefined) ?? [];
  if (who === "person") {
    if (cmd === "brief_set") return "brief";
    if (cmd === "review_submit") return "send";
    if (cmd === "version_accept") return "accept";
    if (cmd === "review_comment_add" && command.version != null && !command.place) return "pick";
    if (cmd === "review_thread_add" || cmd === "review_comment_add") return "comment";
    return "other";
  }
  if (cmd === "version_save") return "save";
  if (cmd === "version_restore") return "restore";
  if (cmd === "review_clip_make") return (command.recipe as { kind?: string } | undefined)?.kind === "replay" ? "replays" : "clips";
  if (cmd === "review_clip_put") return "clips";
  if (cmd === "check_all") return "check";
  if (AGENT_READS.has(cmd)) return "read";
  if (cmd === "review_thread_add" || cmd === "review_comment_add") {
    if (options.length > 0) return "question";
    return cmd === "review_thread_add" && command.version != null ? "present" : "answer";
  }
  return cmd.startsWith("review_") || cmd.startsWith("brief_") ? "other" : "edit";
}

/** The first Id of `key` anywhere in `ids`. */
export function firstId(ids: unknown, key: string): number | undefined {
  if (Array.isArray(ids)) {
    for (const item of ids) {
      const found = firstId(item, key);
      if (found !== undefined) return found;
    }
    return undefined;
  }
  if (!ids || typeof ids !== "object") return undefined;
  const record = ids as Record<string, unknown>;
  if (typeof record[key] === "number") return record[key] as number;
  for (const inner of Object.values(record)) {
    const found = firstId(inner, key);
    if (found !== undefined) return found;
  }
  return undefined;
}

/** The review clips a write made, in order. */
function madeClips(event: Recorded): number[] {
  const ids = event.ids as { clips?: Array<{ clip?: number }>; clip?: number } | undefined;
  if (typeof ids?.clip === "number") return [ids.clip];
  return (ids?.clips ?? []).flatMap((made) => (typeof made.clip === "number" ? [made.clip] : []));
}

/** The thread a review write went to, and the comment it wrote: a new thread's first, a reply's last. */
function written(event: Recorded): { thread: number; comment: number } | undefined {
  const made = (event.ids as { thread?: { thread?: number; comments?: Array<{ comment?: number }> } } | undefined)?.thread;
  const comments = made?.comments ?? [];
  const comment = (event.command.cmd === "review_thread_add" ? comments[0] : comments.at(-1))?.comment;
  const thread = made?.thread;
  return thread !== undefined && comment !== undefined ? { thread, comment } : undefined;
}

/** Groups the session into beats a visitor steps through. */
export function beats(recording: Recording): Beat[] {
  const out: Beat[] = [];
  let activity: string | undefined;
  const firstCommented = recording.events.find(
    (e) => e.who === "person" && (e.command.place as Place | undefined)?.moment,
  );
  const watched = (firstCommented?.command.place as Place | undefined)?.moment?.clip;
  for (const event of recording.events) {
    if (event.who === "agent" && event.command.cmd === "review_status") {
      activity = (event.command.activity as string | undefined) ?? undefined;
      continue;
    }
    const kind = kindOf(event);
    const last = out.at(-1);
    const note = event.stamp?.note ?? undefined;
    const lastNote = last?.events.at(-1)?.stamp?.note ?? undefined;
    if (last && last.kind === kind && last.who === event.who && RUNS.has(kind) && note === lastNote) {
      last.events.push(event);
      continue;
    }
    const beat: Beat = { who: event.who, kind, events: [event], focus: { kind: "none" } };
    if (activity && event.who === "agent") beat.activity = activity;
    activity = undefined;
    const place = event.command.place as Place | undefined;
    const made = written(event);
    if (kind === "clips") {
      const clips = madeClips(event);
      const clip = watched !== undefined && clips.includes(watched) ? watched : clips[0];
      if (clip !== undefined) beat.focus = { kind: "play", clip };
    } else if (kind === "question" && made) {
      const options = event.command.options as number[];
      beat.focus = { kind: "option", comment: made.comment, version: options[0]! };
    } else if (kind === "pick" && made) {
      const question = [...out].reverse().find((b) => b.kind === "question" && b.focus.kind === "option");
      if (question?.focus.kind === "option")
        beat.focus = { kind: "option", comment: question.focus.comment, version: event.command.version as number };
    } else if ((kind === "comment" || kind === "answer") && made && place?.moment) {
      beat.focus = { kind: "place", ...made, compare: place.compare != null };
    }
    out.push(beat);
  }
  return out;
}

const seconds = (t: number) => `${Number(t.toFixed(2))} s`;

function quote(text: string, most = 140): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return `“${flat.length > most ? `${flat.slice(0, most - 1).trimEnd()}…` : flat}”`;
}

function moment(place: Place | undefined, names: Names): string {
  const at = place?.moment;
  if (!at) return "";
  const clip = names.clip(at.clip) ?? `clip ${at.clip}`;
  const when = at.to == null ? `at ${seconds(at.from)}` : `from ${seconds(at.from)} to ${seconds(at.to)}`;
  const part = place?.spot?.parts?.[0];
  const spot = part ? `, with a spot on the ${names.part(part) ?? part}` : "";
  return ` on ${clip} ${when}${spot}`;
}

/** What a beat shows, in a line: who does what, from the recorded commands. */
export function caption(beat: Beat, names: Names): string {
  const [first] = beat.events;
  const command = first!.command;
  const count = beat.events.length;
  switch (beat.kind) {
    case "brief":
      return `You brief the agent: ${quote(String(command.words ?? ""))}, for ${String(command.purpose ?? "your use")}.`;
    case "save": {
      const version = firstId(first!.ids, "version");
      const label = command.label ? ` “${String(command.label)}”` : "";
      return `The agent saves v${version ?? "?"}${label}${command.summary ? `: ${String(command.summary)}` : ""}.`;
    }
    case "clips": {
      const made = beat.events.flatMap(madeClips);
      const span = made.length > 1 ? `, from ${names.clip(made[0]!) ?? "the first"} to ${names.clip(made.at(-1)!) ?? "the last"}` : "";
      return `The agent writes ${made.length} review ${made.length === 1 ? "clip" : "clips"} to show its work${span}.`;
    }
    case "replays": {
      const made = beat.events.flatMap(madeClips);
      const titles = made.map((clip) => names.clip(clip)).filter(Boolean).join(", ");
      return `The agent plays ${made.length === 1 ? "a clip" : `${made.length} clips`} again on the new version${titles ? `: ${titles}` : ""}.`;
    }
    case "check": {
      const last = beat.events.at(-1)!;
      return `The agent checks every frame of v${String(last.command.version ?? "")}’s clips for gaps, tears and jitter: ${last.found ?? "done"}.`;
    }
    case "edit": {
      const note = first!.stamp?.note;
      return note
        ? `The agent edits the model: ${note} (${count} ${count === 1 ? "change" : "changes"}).`
        : `The agent makes ${count} ${count === 1 ? "edit" : "edits"} to the model.`;
    }
    case "restore":
      return `The agent goes back to v${String(command.version)} to build on it.`;
    case "present":
      return `The agent presents v${String(command.version)}: ${quote(String(command.body ?? ""))}`;
    case "question": {
      const options = (command.options as number[]).map((v) => `v${v}`).join(" or ");
      return `The agent asks${moment(command.place as Place, names)}: ${quote(String(command.body ?? ""))} You can play ${options}.`;
    }
    case "answer":
      return `The agent answers${moment(command.place as Place, names)}: ${quote(String(command.body ?? ""))}`;
    case "read":
      return "The agent reads your comments, with the frames they point at, and gets to work.";
    case "comment":
      return `You comment${moment(command.place as Place, names)}: ${quote(String(command.body ?? ""))}`;
    case "pick":
      return `You pick v${String(command.version)}.`;
    case "send":
      return "You press Send. Your comments go to the agent together.";
    case "accept":
      return `You accept v${String(command.version)}. That is the character.`;
    default:
      return beat.who === "agent" ? "The agent works on the review." : "You work on the review.";
  }
}

type IdKind = "thread" | "comment" | "version" | "clip";
const ID_KEYS: Record<string, IdKind> = {
  thread: "thread",
  threads: "thread",
  comment: "comment",
  version: "version",
  options: "version",
  compare: "version",
  clip: "clip",
  clips: "clip",
};

/**
 * Sends recorded commands to the host in this tab. The visitor may write
 * comments of their own between beats, so every Id a recorded reply handed
 * out is mapped onto the one this host handed out in its place.
 */
export class Replayer {
  readonly #send: (command: Command) => Promise<ResponseBody>;
  readonly #ids: Record<IdKind, Map<number, number>> = {
    thread: new Map(),
    comment: new Map(),
    version: new Map(),
    clip: new Map(),
  };
  readonly #batches = new Map<string, string>();

  constructor(send: (command: Command) => Promise<ResponseBody>) {
    this.#send = send;
  }

  /** This host's Id for a recorded one. */
  id(kind: IdKind, recorded: number): number {
    return this.#ids[kind].get(recorded) ?? recorded;
  }

  async apply(event: Recorded, session: number): Promise<void> {
    if (event.replay === false) return;
    const command = { ...(this.#rewrite(event.command) as object), session } as Record<string, unknown>;
    if (event.stamp) command.stamp = event.stamp;
    const body = await this.#send(command as unknown as Command);
    this.#learn(event.ids, body);
  }

  #rewrite(value: unknown, key?: string): unknown {
    const kind = key === undefined ? undefined : ID_KEYS[key];
    if (kind && typeof value === "number") return this.id(kind, value);
    if (key === "batch" && typeof value === "string") return this.#batches.get(value) ?? value;
    if (Array.isArray(value)) return value.map((item) => this.#rewrite(item, kind ? key : undefined));
    if (value && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).map(([name, inner]) => [name, this.#rewrite(inner, name)]));
    }
    return value;
  }

  #learn(recorded: unknown, actual: unknown, key?: string): void {
    const kind = key === undefined ? undefined : ID_KEYS[key];
    if (kind && typeof recorded === "number" && typeof actual === "number") {
      this.#ids[kind].set(recorded, actual);
    } else if (key === "batch" && typeof recorded === "string" && typeof actual === "string") {
      this.#batches.set(recorded, actual);
    } else if (Array.isArray(recorded) && Array.isArray(actual)) {
      recorded.forEach((item, index) => this.#learn(item, actual[index], kind ? key : undefined));
    } else if (recorded && typeof recorded === "object" && actual && typeof actual === "object") {
      for (const [name, inner] of Object.entries(recorded)) {
        this.#learn(inner, (actual as Record<string, unknown>)[name], name);
      }
    }
  }
}

/** How long a beat stays before the next, while playing: longer for more to read. */
export function dwell(text: string, focus: Focus): number {
  const reading = 1500 + text.length * 35;
  const watching = focus.kind === "none" ? 2500 : 5500;
  return Math.min(9000, Math.max(reading, watching));
}
