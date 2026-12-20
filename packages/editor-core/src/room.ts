/**
 * The review room's rules, from Rust: what the person sees of an agent's
 * rounds, review clips and comments. The native Editor shows the same
 * answers. Everything here is worked out by the wasm module from what the
 * page passes in; the page reads the host and keeps the room's working
 * state. These types mirror `catchlight_editor_view::room`.
 */

import type {
  Camera,
  CheckLevel,
  CheckProblem,
  CheckRun,
  ClipMoment,
  Command,
  EditHistoryEntry,
  NodeId,
  Review,
  ReviewAuthor,
  ReviewClipInfo,
  ReviewPlace,
  SessionId,
  ThreadId,
  VersionInfo,
} from "./protocol.gen.js";

export type Which = "A" | "B";
/** What one side of a compare shows. */
/** A saved version, Live, or the brief's drawing, which is a picture only. */
export type Side = "live" | "drawing" | { version: number };
export type ViewMode = "live" | "version" | "compare";
export type CompareLayout = "side_by_side" | "wipe" | "flip";
export type Link = "camera" | "pose" | "time";
/** A review clip by its Id, or one of the model's animations by name. */
export type ClipRef = { review: number } | { animation: string };
export type Speed = "quarter" | "half" | "full";
export type Looping = "off" | "whole" | "span";
export type ClipCamera = "clip" | "mine";
export type Verdict = "right" | "needs_work";
export type SavedBy = "agent" | "person";
export type MarkerState = "unsent" | "sent" | "answered";

export interface Viewer {
  id: string;
  name: string;
}

/** What the host last listed. */
export interface RoomKnown {
  /** Oldest first. */
  versions: readonly VersionInfo[];
  accepted?: number | null;
  review: Review;
  /** Oldest first. */
  clips: readonly ReviewClipInfo[];
  viewer?: Viewer | null;
}

export interface Animation {
  name: string;
  length: number;
  timestep: number;
}

export interface HeldClip {
  clip: ClipRef;
  title: string;
  note: string | null;
  /** Seconds from its start to its last frame. */
  end: number;
  timestep: number;
  camera: boolean;
  voice: boolean;
}

export interface Playhead {
  frame: number;
  time: number;
  playing: boolean;
  clip_camera: boolean;
}

export interface TimelineSettings {
  speed: Speed;
  looping: Looping;
  /** Seconds from the held clip's start, in order. */
  span: [number, number] | null;
  camera: ClipCamera;
}

export interface Comparing {
  a: Side;
  b: Side;
  /** Each side's version is open; Live always is. */
  ready: [boolean, boolean];
  layout: CompareLayout;
  flip: Which;
  camera: boolean;
  pose: boolean;
  time: boolean;
}

/** What changed in the round, as the page read it between two versions. */
export interface ChangedRead {
  from: number;
  to: number;
  /** The diff's lines for the agent, item by item. */
  summary?: string[];
  /** The diff's lines for the person, in plain words. */
  plain?: string[];
  notes?: Array<[ReviewAuthor | null, string]>;
  error?: string | null;
  reading?: boolean;
}

/** The room's working state, as the page keeps it. */
export interface RoomWorking {
  animations?: readonly Animation[];
  held?: HeldClip | null;
  at?: Playhead | null;
  settings?: TimelineSettings;
  /** The option on show: its question's comment and its version. */
  looking?: [number, number] | null;
  focused?: ThreadId | null;
  manual?: boolean;
  /** The version held on show. */
  shown?: number | null;
  compare?: Comparing | null;
  /** Edits since the newest version, for Live's label. */
  live_edits?: number | null;
  changed?: ChangedRead | null;
  all_changes?: boolean;
  checks?: CheckRun | null;
  /** The round whose checks show under their line. */
  checks_open?: number | null;
  /** The round whose detail the person opened or closed, and which. */
  detail?: [number, boolean] | null;
  /** The character job has a drawing to compare with. */
  drawing?: boolean;
  /** Part names, for the chips of comments with a spot and the checks. */
  names?: Record<NodeId, string>;
}

export interface RoundChip {
  version: number;
  label: string;
  title: string;
  by: SavedBy;
  accepted: boolean;
  selected: boolean;
  side: Which | null;
}

export interface RoundsStrip {
  chips: RoundChip[];
  live: { label: string; title: string; selected: boolean; side: Which | null };
  empty: string | null;
}

export interface MoreButton {
  label: string;
  all: boolean;
}

export interface WhatChanged {
  heading: string;
  notes: string[];
  lines: string[];
  more: MoreButton | null;
  note: string | null;
}

export interface CheckLine {
  index: number;
  level: CheckLevel;
  /** In plain words. */
  text: string;
  /** The agent's own line. */
  detail: string;
}

export type CheckKind = "rest" | "seams" | "motion";

export interface CheckGroup {
  check: CheckKind;
  level: CheckLevel;
  line: string;
  /** "Compare with the drawing", on a rest check that did not pass. */
  compare: string | null;
  problems: CheckLine[];
}

export interface RoundChecks {
  line: string;
  /** The agent's own line. */
  title: string;
  level: CheckLevel;
  failed: boolean;
  open: boolean;
  toggle: string;
  groups: CheckGroup[];
}

export interface VerdictButton {
  verdict: Verdict;
  label: string;
  title: string;
  active: boolean;
}

export interface RoundClip {
  clip: number;
  number: number;
  title: string;
  length_text: string;
  verdict: Verdict | null;
  from: "hand" | "threads" | "accepted" | null;
  /** Why it shows that verdict. */
  why: string | null;
  buttons: [VerdictButton, VerdictButton];
  playing: boolean;
  play: string;
}

export interface OptionButton {
  version: number;
  label: string;
  title: string;
  looking: boolean;
  picked: boolean;
  ticked: boolean;
}

export interface QuestionView {
  thread: ThreadId;
  comment: number;
  author: string;
  body: string;
  options: OptionButton[];
  plays: string | null;
  pick: { label: string; title: string; version: number | null };
  picked: number | null;
}

export interface RoundCard {
  version: number;
  heading: string;
  by: string;
  /** "Accepted", or "Accepted v8 · label" when another version is. */
  accepted: string | null;
  summary: string | null;
  changed: WhatChanged | null;
  clips: RoundClip[];
  no_clips: string | null;
  questions: QuestionView[];
  checks: RoundChecks | null;
  /** The summary, what changed and the checks show. */
  detail: boolean;
  detail_toggle: string;
}

export interface ClipItem {
  clip: ClipRef;
  title: string;
  length_text: string;
  sound: boolean;
  selected: boolean;
  comments: number;
  note: string | null;
}

export interface ClipGroup {
  version: number | null;
  heading: string;
  clips: ClipItem[];
}

export interface ClipList {
  groups: ClipGroup[];
  animations: ClipItem[];
  empty: string | null;
}

export interface TransportButton {
  label: string;
  icon: string;
  title: string;
  active: boolean;
}

export interface Marker {
  thread: ThreadId;
  comment: number;
  from: number;
  to: number | null;
  state: MarkerState;
  title: string;
  focused: boolean;
}

export interface Transport {
  clip: ClipRef;
  title: string;
  note: string | null;
  length: number;
  timestep: number;
  time: number;
  frame: number;
  playing: boolean;
  time_text: string;
  frame_text: string;
  play: TransportButton;
  step_back: TransportButton;
  step_forward: TransportButton;
  speeds: Array<{ speed: Speed; label: string; active: boolean }>;
  loops: Array<{ looping: Looping; label: string; title: string; active: boolean; enabled: boolean }>;
  span: { from: number; to: number; text: string; clear: string } | null;
  camera: { camera: ClipCamera; clip_label: string; mine_label: string; title: string } | null;
  silent: string | null;
  markers: Marker[];
  ticks: Array<{ time: number; label: string }>;
  comment: string;
  comment_title: string;
}

export interface Timeline {
  list: ClipList;
  transport: Transport | null;
  pick: string | null;
}

export interface ViewButton {
  mode: ViewMode;
  label: string;
  title: string;
  active: boolean;
  enabled: boolean;
}

export interface SideChoice {
  side: Side;
  label: string;
  selected: boolean;
}

export interface SideView {
  which: Which;
  side: Side;
  label: string;
  title: string;
  ready: boolean;
  choices: SideChoice[];
}

export interface CompareBar {
  layout: CompareLayout;
  sides: [SideView, SideView];
  layouts: Array<{ layout: CompareLayout; label: string; icon: string; title: string; active: boolean }>;
  links: Array<{ link: Link; label: string; title: string; on: boolean }>;
  labels: Array<{ which: Which; text: string; at_right: boolean }>;
  divider: { draggable: boolean; title: string } | null;
  flip: { label: string; title: string; shows: Which } | null;
}

export interface PlaceChip {
  label: string;
  title: string;
  show: string | null;
}

/** Everything the room shows. */
export interface RoomShow {
  strip: RoundsStrip;
  card: RoundCard | null;
  /** The version the round's changes count from, and the round's. */
  round_pair: [number, number] | null;
  /** The round's changes item by item, as the agent reads them. */
  raw_changes: { heading: string; lines: string[] } | null;
  timeline: Timeline;
  /** `null` in manual mode, which shows Live. */
  switch: { buttons: [ViewButton, ViewButton, ViewButton] } | null;
  mode: ViewMode;
  compare: CompareBar | null;
  places: Array<{ thread: ThreadId; comment: number; chip: PlaceChip }>;
}

export interface FrameAsk {
  thread: ThreadId;
  comment: number;
  body: string;
  /** `null` for a nudge made at the thread's pose. */
  moment: ClipMoment | null;
  nudged: boolean;
  revision: number;
  version: number | null;
  camera: Camera | null;
  size: [number, number];
  close: Camera | null;
  whole: [number, number];
  room: number;
}

/** A picture to draw, and what to draw it with when the host refuses the first. */
export interface FrameDraw {
  command: Extract<Command, { cmd: "clip_render" | "review_nudge_render" }>;
  fallback: Extract<Command, { cmd: "clip_render" }> | null;
}

export type VerdictWrite =
  | { kind: "reply"; thread: ThreadId; body: string }
  | { kind: "open"; place: ReviewPlace; body: string };

export interface ConnectCard {
  title: string;
  text: string;
  prompt: { heading: string; text: string; copy: string };
  skill: { heading: string; text: string; copy: string };
  door_heading: string;
  door: Array<[string, string]>;
  door_closed: string | null;
  preferences: { heading: string; text: string; empty: string; hint: string } | null;
  footnote: string;
  close: string;
}

/** The wasm function behind every rule. */
export type RoomFunction = (request: string) => string;

/** Asks the wasm module; each call is synchronous and changes nothing. */
export class RoomRules {
  readonly #room: RoomFunction;

  constructor(room: RoomFunction) {
    this.#room = room;
  }

  #ask<T>(request: object): T {
    return JSON.parse(this.#room(JSON.stringify(request))) as T;
  }

  show(known: RoomKnown, working: RoomWorking = {}): RoomShow {
    return this.#ask({ want: "show", known, working });
  }

  /** The frames Send draws for each unsent comment at a moment or span. */
  frames(known: RoomKnown, session: SessionId, viewport: [number, number]): Array<{ ask: FrameAsk; draws: FrameDraw[]; problem: string }> {
    return this.#ask({ want: "frames", known, session, viewport });
  }

  /** Throws when the review has no such clip. */
  verdict(known: RoomKnown, clip: number, verdict: Verdict): VerdictWrite {
    return this.#ask({ want: "verdict", known, clip, verdict });
  }

  /** A and B for option `version`, and the side it is on; `null` when it is the only one. */
  option(options: readonly number[], version: number, before: number | undefined): [number, number, Which] | null {
    return this.#ask({ want: "option", options, version, before: before ?? null });
  }

  notes(entries: readonly EditHistoryEntry[], from: number, to: number): Array<[ReviewAuthor | null, string]> {
    return this.#ask({ want: "notes", entries, from, to });
  }

  editsSince(entries: readonly EditHistoryEntry[], current: number, rev: number): number | null {
    return this.#ask({ want: "edits_since", entries, current, rev });
  }

  compareDefault(known: RoomKnown, unchanged: boolean): [Side, Side] | null {
    return this.#ask({ want: "compare_default", known, unchanged });
  }

  /** The seconds playing loops over, for a clip ending at `end`. */
  loopRange(settings: TimelineSettings, end: number): [number, number] | null {
    return this.#ask({ want: "loop_range", settings, end });
  }

  playFrom(time: number, looping: [number, number] | null, end: number, timestep: number): number {
    return this.#ask({ want: "play_from", time, looping, end, timestep });
  }

  draggedSpan(start: number, seconds: number, end: number, timestep: number): [number, number] | null {
    return this.#ask({ want: "dragged_span", start, seconds, end, timestep });
  }

  /** The reply's words that pick `version`. */
  pickBody(version: number): string {
    return this.#ask({ want: "pick", version });
  }

  /** Older first, Live last, so a compare reads from before to after. */
  inOrder(one: Side, other: Side): [Side, Side] {
    return this.#ask({ want: "in_order", one, other });
  }

  /** Problem `index` of `run`, the clip it is on, and the view framed on it. Throws for no such problem. */
  check(run: CheckRun, index: number): { problem: CheckProblem; clip: ClipRef | null; camera: Camera } {
    return this.#ask({ want: "check", run, index });
  }

  /** Where comparing with the drawing looks first: the first place the rest check found to differ, else the drawing's middle. */
  restCenter(run: CheckRun | null): [number, number] {
    return this.#ask({ want: "rest_center", run });
  }

  connect(title: string | undefined, preferences: string | undefined): ConnectCard {
    return this.#ask({ want: "connect", title: title ?? null, preferences: preferences ?? null });
  }
}

export function sameSide(a: Side, b: Side): boolean {
  if (typeof a === "string" || typeof b === "string") return a === b;
  return a.version === b.version;
}


export function sameClip(a: ClipRef | undefined, b: ClipRef | undefined): boolean {
  if (!a || !b) return false;
  if ("review" in a) return "review" in b && a.review === b.review;
  return "animation" in b && a.animation === b.animation;
}
