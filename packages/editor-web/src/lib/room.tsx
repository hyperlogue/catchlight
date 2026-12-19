/**
 * The review room: the person watches the character an agent authors, in
 * rounds of review clips, and comments on a moment or a span of a clip.
 * Nothing here edits the model. What the room shows comes from the rules
 * the native Editor shows through (`editor.room`, from Rust); this hook
 * reads the host, keeps the room's working state and plays the held clip
 * on every view it shows.
 */

import type {
  Camera,
  CheckRun,
  ClipAt,
  ClipRef,
  CompareLayout,
  Comparing,
  ChangedRead,
  FrameDraw,

  Link,
  Looping,
  ReviewAuthor,
  ReviewClip,
  ResponseBody,
  ReviewClipInfo,
  ReviewPlace,
  ReviewTarget,
  RoomKnown,
  RoomShow,
  RoomWorking,
  Session,
  Side,
  Speed,
  ThreadId,
  TimelineSettings,
  Verdict,
  VersionList,
  ViewMode,
  Which,
} from "@catchlight/editor-core";
import { sameClip, sameSide } from "@catchlight/editor-core";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { ReactNode } from "react";

import type { ErrorHandler } from "./authoring.js";
import { useEditor } from "./editor-context.js";
import { useLatest } from "./latest.js";
import type { Reviewer } from "./review.js";
import { useReview } from "./review.js";

export type Instrument = "clip" | "pose";

const SPEEDS: Record<Speed, number> = { quarter: 0.25, half: 0.5, full: 1 };
const NO_VERSIONS: VersionList = { versions: [], kept: "stored" };
const NO_CLIPS: readonly ReviewClipInfo[] = [];
const neverChanges = (): (() => void) => () => {};

function expectResult<R extends ResponseBody["result"]>(
  body: ResponseBody,
  result: R,
): Extract<ResponseBody, { result: R }> {
  if (body.result !== result) throw new Error(`The host answered ${body.result}, not ${result}.`);
  return body as Extract<ResponseBody, { result: R }>;
}

/** The clip held in the timeline, and what plays it. */
interface Held {
  ref: ClipRef;
  title: string;
  note: string | null;
  /** The review clip's revision; `null` for an animation. */
  revision: number | null;
  end: number;
  timestep: number;
  camera: boolean;
  voice: boolean;
  /** Each clip held anew counts up. */
  holds: number;
  /** A review clip's lanes and sound, as the host gave them. */
  clip?: ReviewClip;
  sound?: Uint8Array;
}

/** The brief's drawing, a picture only: one drawing pixel to a world unit, centred on the origin. */
export interface RoomDrawing {
  url: string;
  width: number;
  height: number;
}

/** A compare, with what only the page keeps of it. */
interface Compare extends Comparing {
  /** The side the panels and a clip unlinked in time follow. */
  focus: Which;
  /** The wipe's divider, as a share of the width from the left. */
  wipe: number;
}

export interface RoomPane {
  which: Which | undefined;
  /** `undefined` while its version opens, and for the drawing. */
  session: Session | undefined;
  /** The drawing, on the side that shows it. */
  drawing?: RoomDrawing;
}

export interface RoomState {
  live: Session;
  show: RoomShow;
  instrument: Instrument;
  chooseInstrument(instrument: Instrument): void;
  /** What the viewport shows: one pane, or a compare's two. */
  panes: RoomPane[];
  compare: Compare | undefined;
  /** The session on show, which a comment and posing go to. */
  shown: Session | undefined;
  at: ClipAt | undefined;
  /** The camera the held clip puts on the view, while its camera drives. */
  clipCamera: Camera | undefined;
  busy: boolean;
  connecting: boolean;
  setConnecting(open: boolean): void;

  hold(ref: ClipRef): Promise<void>;
  playRoundClip(clip: number): Promise<void>;
  release(): void;
  toggle(): void;
  play(): void;
  pause(): void;
  step(frames: number): void;
  seek(seconds: number): void;
  setSpeed(speed: Speed): void;
  setLoop(looping: Looping): void;
  setClipCamera(mine: boolean): void;
  press(seconds: number): void;
  drag(seconds: number): void;
  releasePress(): void;
  clearSpan(): void;
  openMarker(thread: ThreadId, comment: number): void;
  /** Opens the composer where the timeline is, with the camera seen through. */
  commentHere(camera: Camera | undefined): void;
  /** A click on a paused review clip leaves a spot with the parts under it; whether it did. */
  spotAt(session: Session, world: [number, number], camera: Camera): boolean;
  showPlace(thread: ThreadId, comment: number): Promise<void>;
  showCheck(index: number): Promise<void>;
  setVerdict(clip: number, verdict: Verdict): Promise<void>;
  lookAtOption(comment: number, version: number): Promise<void>;
  pick(thread: ThreadId, version: number): Promise<void>;
  showAllChanges(all: boolean): void;
  /** Opens or closes the round card's summary, changes and checks. */
  showRoundDetail(open: boolean): void;
  /** Opens or closes the checks under their line. */
  showCheckDetails(open: boolean): void;
  /**
   * The round's rest pose beside the brief's drawing, side by side, at the
   * drawing's own size, on the first place the rest check found to differ.
   */
  compareWithDrawing(): void;
  /** The stage's height in CSS pixels, which the drawing is shown at its own size by. */
  setStageHeight(height: number): void;

  setViewMode(mode: ViewMode): void;
  holdVersion(version: number): void;
  backToLive(): void;
  compareSides(a: Side, b: Side, layout?: CompareLayout): void;
  compareFromStrip(dragged: Side, onto: Side): void;
  setSide(which: Which, side: Side): void;
  setLayout(layout: CompareLayout): void;
  setLink(link: Link, on: boolean): void;
  flip(): void;
  setWipe(share: number): void;
  focusSide(which: Which): void;
  /**
   * The camera of a placed comment, asked to be put on the view; `keep`
   * holds it over the fit of a side that opens after it, as the drawing's
   * own size does.
   */
  cameraAsk: { camera: Camera; n: number; keep?: boolean } | undefined;

  /**
   * Draws the frames every unsent comment at a place names and attaches
   * them; `capture` stands in for a host that draws none.
   */
  attachFrames(session: Session, viewport: [number, number], capture?: () => Promise<Blob>): Promise<void>;
}

const RoomContext = createContext<RoomState | undefined>(undefined);

/** `undefined` outside a [`RoomProvider`] or before a model is open. */
export function useRoom(): RoomState | undefined {
  return useContext(RoomContext);
}

export interface RoomProviderProps {
  /** The model being reviewed. */
  live: Session | undefined;
  reviewer?: Reviewer;
  /** Manual mode: the room shows Live and lets clips go. */
  manual?: boolean;
  onError: ErrorHandler;
  /**
   * Draws one frame of what a pane shows, for a host that cannot draw the
   * frames a comment names, as an editor in this tab cannot.
   */
  capture?: () => Promise<Blob>;
  children?: ReactNode;
}

function person(reviewer: Reviewer | undefined): ReviewAuthor {
  return reviewer ? { role: "human", id: reviewer.id, name: reviewer.name } : { role: "human" };
}

function versionsOf(session: Session | undefined): () => VersionList {
  return session?.getVersions ?? (() => NO_VERSIONS);
}

export function RoomProvider({ live, reviewer, manual = false, onError, capture, children }: RoomProviderProps) {
  const editor = useEditor();
  const review = useReview();
  const versions = useSyncExternalStore(
    live?.subscribeVersions ?? neverChanges,
    versionsOf(live),
    versionsOf(live),
  );
  const clips = useSyncExternalStore(
    live?.subscribeReviewClips ?? neverChanges,
    live?.getReviewClips ?? (() => NO_CLIPS),
    live?.getReviewClips ?? (() => NO_CLIPS),
  );
  const revision = useSyncExternalStore(
    live?.subscribe ?? neverChanges,
    live?.getRevision ?? (() => 0),
    live?.getRevision ?? (() => 0),
  );

  const [instrument, setInstrument] = useState<Instrument>("clip");
  const [held, setHeld] = useState<Held>();
  const [settings, setSettings] = useState<TimelineSettings>({
    speed: "full",
    looping: "off",
    span: null,
    camera: "clip",
  });
  const [at, setAt] = useState<ClipAt>();
  const [looking, setLooking] = useState<[number, number]>();
  const [shownVersion, setShownVersion] = useState<number>();
  const [compare, setCompare] = useState<Compare>();
  const [opened, setOpened] = useState<ReadonlyMap<number, Session>>(new Map());
  const [changed, setChanged] = useState<ChangedRead>();
  const [allChanges, setAllChanges] = useState(false);
  const [checks, setChecks] = useState<{ version: number; run: CheckRun | null }>();
  const [liveEdits, setLiveEdits] = useState<number | null>(null);
  const [detail, setDetail] = useState<[number, boolean]>();
  const [checksOpen, setChecksOpen] = useState<number>();
  const [drawing, setDrawing] = useState<RoomDrawing>();
  const [stageHeight, setStageHeight] = useState(0);
  const [pending, setPending] = useState(0);
  const [connecting, setConnecting] = useState(false);
  const [cameraAsk, setCameraAsk] = useState<{ camera: Camera; n: number; keep?: boolean }>();
  const holds = useRef(0);
  const dragStart = useRef<number | undefined>(undefined);
  const loaded = useRef(new Map<string, { clip: ReviewClip; sound: Uint8Array | undefined }>());

  const fail = useLatest(onError);
  const run = useCallback(
    async (work: () => Promise<unknown> | unknown): Promise<void> => {
      setPending((n) => n + 1);
      try {
        await work();
      } catch (cause) {
        fail.current(cause);
      } finally {
        setPending((n) => n - 1);
      }
    },
    [fail],
  );

  // A new model starts the room afresh.
  useEffect(() => {
    setHeld(undefined);
    setAt(undefined);
    setLooking(undefined);
    setShownVersion(undefined);
    setCompare(undefined);
    setChanged(undefined);
    setChecks(undefined);
    setDetail(undefined);
    setChecksOpen(undefined);
    loaded.current.clear();
  }, [live]);

  const known = useMemo<RoomKnown>(
    () => ({
      versions: versions.versions,
      accepted: versions.accepted ?? null,
      review: review?.review ?? { threads: [], agents: [], kept: "stored" },
      clips,
      viewer: reviewer ?? null,
    }),
    [versions, review?.review, clips, reviewer],
  );
  const knownNow = useLatest(known);

  // Versions open for the view, each its own read-only session.
  const wanted = useMemo(() => {
    const want = new Set<number>();
    if (manual) return want;
    if (compare) for (const side of [compare.a, compare.b]) if (typeof side === "object") want.add(side.version);
    if (!compare && shownVersion !== undefined) want.add(shownVersion);
    return want;
  }, [compare, shownVersion, manual]);
  const opening = useRef(new Set<number>());
  useEffect(() => {
    if (!live) return;
    for (const version of wanted) {
      if (opened.has(version) || opening.current.has(version)) continue;
      opening.current.add(version);
      void editor.openVersion(live, version).then(
        (session) => {
          opening.current.delete(version);
          setOpened((was) => new Map(was).set(version, session));
        },
        (cause: unknown) => {
          opening.current.delete(version);
          fail.current(cause);
        },
      );
    }
    const unused = [...opened].filter(([version]) => !wanted.has(version));
    if (unused.length === 0) return;
    setOpened((was) => {
      const next = new Map(was);
      for (const [version] of unused) next.delete(version);
      return next;
    });
  }, [wanted, opened, live, editor, fail]);
  // Closed a render after no pane shows them.
  const closing = useRef<Session[]>([]);
  useEffect(() => {
    const keep = new Set(opened.values());
    const gone = closing.current.filter((session) => !keep.has(session));
    closing.current = [...keep];
    for (const session of gone) void editor.closeSession(session.id).catch(() => undefined);
  }, [opened, editor]);

  const sideSession = useCallback(
    (side: Side): Session | undefined =>
      side === "live" ? live : side === "drawing" ? undefined : opened.get(side.version),
    [live, opened],
  );
  const panes = useMemo<RoomPane[]>(() => {
    if (manual || !live) return [{ which: undefined, session: live }];
    if (compare) {
      const pane = (which: Which, side: Side): RoomPane =>
        side === "drawing" && drawing ? { which, session: undefined, drawing } : { which, session: sideSession(side) };
      return [pane("A", compare.a), pane("B", compare.b)];
    }
    if (shownVersion !== undefined) return [{ which: undefined, session: opened.get(shownVersion) }];
    return [{ which: undefined, session: live }];
  }, [manual, live, compare, shownVersion, opened, sideSession, drawing]);
  const shown = compare
    ? panes[compare.focus === "A" ? 0 : 1]?.session
    : panes[0]?.session;

  /** The sessions a held clip plays on: both sides while time is linked, else the one shown. */
  const targets = useMemo<Session[]>(() => {
    if (compare && compare.time) return panes.flatMap((pane) => (pane.session ? [pane.session] : []));
    return shown ? [shown] : [];
  }, [compare, panes, shown]);
  const targetsNow = useLatest(targets);
  const heldNow = useLatest(held);
  const settingsNow = useLatest(settings);
  const primary = (): Session | undefined => targetsNow.current[0];

  const loopRange = useCallback(
    (next: TimelineSettings, end: number) => editor.room.loopRange(next, end),
    [editor],
  );

  const putOn = useCallback(
    (session: Session, clip: Held, time: number, playing: boolean, next: TimelineSettings) => {
      if (clip.clip) session.holdReviewClip(clip.clip, clip.sound, clip.holds, time);
      else if ("animation" in clip.ref) session.holdAnimation(clip.ref.animation, clip.holds, time);
      session.setClipCamera(next.camera === "clip" && clip.camera);
      session.setClipLooping(loopRange(next, clip.end) ?? undefined);
      if (playing) session.playClipFrom(time, SPEEDS[next.speed]);
    },
    [loopRange],
  );

  // A held clip follows the views shown: a version held, Live back, or a
  // compare's sides as they open take it where it was, playing on if it played.
  const holding = useRef<Session[]>([]);
  // Where the clip was when no view held it, as while a compare's versions open.
  const parked = useRef<ClipAt | undefined>(undefined);
  useEffect(() => {
    const clip = held;
    const was = holding.current;
    if (!clip || manual || instrument !== "clip") {
      for (const session of was) session.releaseClip();
      holding.current = [];
      return;
    }
    const same = was.length === targets.length && was.every((s) => targets.includes(s));
    if (same) return;
    const from =
      was.map((s) => s.clipAt()).find((a) => a?.held === clip.holds) ??
      (parked.current?.held === clip.holds ? parked.current : undefined);
    parked.current = from;
    for (const session of was) if (!targets.includes(session)) session.releaseClip();
    for (const session of targets) {
      if (was.includes(session)) continue;
      try {
        putOn(session, clip, from?.time ?? 0, from?.playing ?? false, settingsNow.current);
      } catch (cause) {
        fail.current(cause);
      }
    }
    holding.current = targets;
  }, [held, targets, manual, instrument, putOn, settingsNow, fail]);
  useEffect(
    () => () => {
      for (const session of holding.current) session.releaseClip();
      holding.current = [];
    },
    [],
  );

  // Where the clip is, read as the frames go by.
  useEffect(() => {
    if (!held) {
      setAt(undefined);
      return;
    }
    let frame: number | undefined;
    let last = "";
    const read = () => {
      const now = targetsNow.current[0]?.clipAt();
      const key = now ? `${now.held}:${now.frame}:${now.playing}:${now.clipCamera}:${now.time}` : "";
      if (key !== last) {
        last = key;
        setAt(now && now.held === held.holds ? now : undefined);
      }
      frame = typeof requestAnimationFrame === "function" ? requestAnimationFrame(read) : undefined;
    };
    read();
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  }, [held, targetsNow]);
  const atNow = useLatest(at);
  const readAt = (): ClipAt | undefined => {
    const now = primary()?.clipAt();
    return now && heldNow.current && now.held === heldNow.current.holds ? now : undefined;
  };
  const refreshAt = () => setAt(readAt());

  const each = (change: (session: Session) => void): void => {
    for (const session of targetsNow.current) change(session);
    refreshAt();
  };

  const loadReview = useCallback(
    async (clip: number): Promise<{ clip: ReviewClip; sound: Uint8Array | undefined }> => {
      if (!live) throw new Error("No model is open.");
      const body = await live.queryServer({ cmd: "review_clip_get", clip });
      const got = expectResult(body, "review_clip").clip;
      const key = `${clip}:${got.revision}`;
      const cached = loaded.current.get(key);
      if (cached) return cached;
      let sound: Uint8Array | undefined;
      if (got.sound) {
        const reply = await live.queryServerWith({ cmd: "review_clip_sound_get", clip });
        sound = reply.payload;
      }
      const made = { clip: got, sound };
      loaded.current.set(key, made);
      return made;
    },
    [live],
  );

  const hold = useCallback(
    async (ref: ClipRef): Promise<Held> => {
      if (!live) throw new Error("No model is open.");
      let next: Held;
      holds.current += 1;
      if ("review" in ref) {
        const { clip, sound } = await loadReview(ref.review);
        next = {
          ref,
          title: clip.title,
          note: clip.note ?? null,
          revision: clip.revision,
          end: Math.max(0, clip.length - 1) * clip.timestep,
          timestep: clip.timestep,
          camera: (clip.camera?.length ?? 0) > 0,
          voice: !!clip.sound,
          holds: holds.current,
          clip,
          ...(sound ? { sound } : {}),
        };
      } else {
        const body = live.query({ cmd: "clip_list" });
        const found = expectResult(body, "clips").clips.find((c) => c.name === ref.animation);
        if (!found || found.length <= 0 || found.timestep <= 0)
          throw new Error(`The animation “${ref.animation}” could not be played.`);
        next = {
          ref,
          title: found.name,
          note: null,
          revision: null,
          end: Math.max(0, found.length - 1) * found.timestep,
          timestep: found.timestep,
          camera: false,
          voice: false,
          holds: holds.current,
        };
      }
      const nextSettings: TimelineSettings = {
        ...settingsNow.current,
        span: null,
        looping: settingsNow.current.looping === "span" ? "off" : settingsNow.current.looping,
      };
      for (const session of holding.current) session.releaseClip();
      holding.current = [];
      for (const session of targetsNow.current) putOn(session, next, 0, false, nextSettings);
      holding.current = targetsNow.current;
      settingsNow.current = nextSettings;
      heldNow.current = next;
      setSettings(nextSettings);
      setHeld(next);
      setInstrument("clip");
      refreshAt();
      return next;
    },
    [live, loadReview, putOn],
  );

  const playNow = (): void => {
    const clip = heldNow.current;
    const now = readAt();
    if (!clip || !now) return;
    const range = loopRange(settingsNow.current, clip.end);
    const from = editor.room.playFrom(now.time, range, clip.end, clip.timestep);
    each((session) => {
      session.setClipLooping(range ?? undefined);
      session.playClipFrom(from, SPEEDS[settingsNow.current.speed]);
    });
  };
  const pauseNow = (): void => {
    const now = readAt();
    if (!now) return;
    each((session) => session.pauseClipOn(now.frame));
  };
  const seekNow = (seconds: number): void => {
    const clip = heldNow.current;
    const now = readAt();
    if (!clip || !now) return;
    const time = Math.min(Math.max(seconds, 0), clip.end);
    if (now.playing) each((session) => session.playClipFrom(time, SPEEDS[settingsNow.current.speed]));
    else each((session) => session.seekClip(time));
  };
  const setLoopNow = (looping: Looping): void => {
    if (looping === "span" && !settingsNow.current.span)
      throw new Error("Drag on the timeline to choose a span first.");
    const next = { ...settingsNow.current, looping };
    settingsNow.current = next;
    setSettings(next);
    const clip = heldNow.current;
    const now = readAt();
    if (!clip || !now) return;
    const range = loopRange(next, clip.end);
    each((session) => session.setClipLooping(range ?? undefined));
    if (now.playing || looping === "span") playNow();
  };
  const loopSpan = (from: number, to: number): void => {
    const clip = heldNow.current;
    if (!clip) return;
    const span: [number, number] = [Math.min(Math.max(from, 0), clip.end), Math.min(Math.max(to, 0), clip.end)];
    settingsNow.current = { ...settingsNow.current, span };
    setSettings(settingsNow.current);
    setLoopNow("span");
  };
  const clearSpanNow = (): void => {
    const next: TimelineSettings = {
      ...settingsNow.current,
      span: null,
      looping: settingsNow.current.looping === "span" ? "off" : settingsNow.current.looping,
    };
    settingsNow.current = next;
    setSettings(next);
    const clip = heldNow.current;
    if (clip) {
      const range = loopRange(next, clip.end);
      each((session) => session.setClipLooping(range ?? undefined));
    }
  };

  const placeNow = (camera: Camera | undefined): ReviewPlace => {
    const clip = heldNow.current;
    const now = readAt();
    if (!clip || !("review" in clip.ref) || clip.revision === null || !now)
      throw new Error("Play a review clip to comment on a moment of it.");
    const span = settingsNow.current.span;
    return {
      moment: {
        clip: clip.ref.review,
        revision: clip.revision,
        from: span ? span[0] : now.time,
        ...(span ? { to: span[1] } : {}),
      },
      ...(camera ? { camera } : {}),
    };
  };

  /** Holds the clip `place` names, paused at its moment or looping its span. */
  const playPlace = async (place: ReviewPlace): Promise<void> => {
    const moment = place.moment;
    if (moment) {
      if (!knownNow.current.clips.some((c) => c.clip === moment.clip))
        throw new Error("The clip that comment is about was removed.");
      if (!sameClip(heldNow.current?.ref, { review: moment.clip })) await hold({ review: moment.clip });
      if (moment.to !== null && moment.to !== undefined) loopSpan(moment.from, moment.to);
      else {
        clearSpanNow();
        pauseNow();
        seekNow(moment.from);
      }
      setInstrument("clip");
    } else if (place.compare === null || place.compare === undefined) {
      throw new Error("That comment names no moment of a clip.");
    }
    if (place.camera) setCameraAsk((was) => ({ camera: place.camera!, n: (was?.n ?? 0) + 1 }));
  };

  const compareSidesNow = (a: Side, b: Side, layout?: CompareLayout): void => {
    if (sameSide(a, b)) throw new Error("Choose two different versions to compare.");
    if (manual) throw new Error("Turn off Manual mode to compare versions.");
    for (const side of [a, b])
      if (side === "drawing") {
        if (!drawingNow.current) throw new Error("This character has no drawing to compare with.");
      } else if (side !== "live" && !knownNow.current.versions.some((v) => v.version === side.version))
        throw new Error(`Version ${side.version} is not among this model's versions.`);
    setCompare((was) => {
      const focus: Which =
        (was === undefined && shownVersion === undefined && b === "live") ||
        (shownVersion !== undefined && typeof b === "object" && b.version === shownVersion)
          ? "B"
          : "A";
      return {
        a,
        b,
        ready: [true, true],
        layout: layout ?? was?.layout ?? "side_by_side",
        flip: focus,
        camera: was?.camera ?? true,
        pose: was?.pose ?? true,
        time: was?.time ?? true,
        focus,
        wipe: was?.wipe ?? 0.5,
      };
    });
    setShownVersion(undefined);
  };

  const holdVersionNow = (version: number): void => {
    if (!knownNow.current.versions.some((v) => v.version === version))
      throw new Error(`Version ${version} is not among this model's versions.`);
    setCompare(undefined);
    setShownVersion(version);
  };

  const sendAuthored = async (
    command: Parameters<Session["sendReview"]>[0],
  ): Promise<void> => {
    if (!live) throw new Error("No model is open.");
    await live.sendReview(command);
  };

  // What changed in the round, read whenever the round moves on.
  const show0 = useMemo(
    () => editor.room.show(known, { manual: true }),
    [editor, known],
  );
  const pair = show0.round_pair;
  const pairKey = pair ? `${pair[0]}:${pair[1]}` : "";
  useEffect(() => {
    if (!live || !pair) {
      setChanged(undefined);
      return;
    }
    const [from, to] = pair;
    let current = true;
    setChanged({ from, to, reading: true });
    const rev = (version: number) => known.versions.find((v) => v.version === version)?.rev;
    void (async () => {
      try {
        const diff = expectResult(
          await live.queryServer({
            cmd: "model_diff",
            from: { at: "version", version: from },
            to: { at: "version", version: to },
          }),
          "model_diff",
        );
        let notes: ChangedRead["notes"] = [];
        const fromRev = rev(from);
        const toRev = rev(to);
        try {
          const history = expectResult(await live.queryServer({ cmd: "edit_history_get" }), "edit_history");
          if (fromRev !== undefined && toRev !== undefined)
            notes = editor.room.notes(history.entries, fromRev, toRev);
        } catch {
          // A history that no longer reaches back only loses the notes.
        }
        if (current) setChanged({ from, to, summary: diff.summary, plain: diff.plain ?? [], notes });
      } catch (cause) {
        if (current) setChanged({ from, to, error: cause instanceof Error ? cause.message : String(cause) });
      }
    })();
    return () => {
      current = false;
    };
  }, [live, pairKey, editor]);

  // The checks the agent kept beside the round's version.
  const roundVersion = show0.card?.version;
  useEffect(() => {
    if (!live || roundVersion === undefined) {
      setChecks(undefined);
      return;
    }
    let current = true;
    void live
      .queryServer({ cmd: "check_get", version: roundVersion })
      .then((body) => {
        if (current) setChecks({ version: roundVersion, run: expectResult(body, "check_run").run ?? null });
      })
      .catch(() => {
        if (current) setChecks({ version: roundVersion, run: null });
      });
    return () => {
      current = false;
    };
  }, [live, roundVersion, versions]);

  // The brief's drawing, from the character job; none when the host keeps no job.
  useEffect(() => {
    if (!live) {
      setDrawing(undefined);
      return;
    }
    let current = true;
    let made: string | undefined;
    void (async () => {
      try {
        const reply = await live.queryServerWith({ cmd: "character_job_file_get", key: "drawing" });
        if (!reply.payload) throw new Error("no drawing");
        const url = URL.createObjectURL(new Blob([reply.payload as BlobPart]));
        made = url;
        const image = new Image();
        image.src = url;
        await image.decode();
        if (current) setDrawing({ url, width: image.naturalWidth, height: image.naturalHeight });
        else URL.revokeObjectURL(url);
      } catch {
        if (made) URL.revokeObjectURL(made);
        made = undefined;
        if (current) setDrawing(undefined);
      }
    })();
    return () => {
      current = false;
    };
  }, [live, versions]);
  // The drawing shown last stays until another replaces it.
  const drawnUrl = useRef<string | undefined>(undefined);
  useEffect(() => {
    const was = drawnUrl.current;
    drawnUrl.current = drawing?.url;
    if (was && was !== drawing?.url) URL.revokeObjectURL(was);
  }, [drawing]);
  useEffect(
    () => () => {
      if (drawnUrl.current) URL.revokeObjectURL(drawnUrl.current);
    },
    [],
  );
  const drawingNow = useLatest(drawing);
  // A compare showing the drawing goes back to Live once there is none.
  useEffect(() => {
    if (!drawing && compare && (compare.a === "drawing" || compare.b === "drawing")) setCompare(undefined);
  }, [drawing, compare]);

  // Edits on Live since the newest version, for its label and the default compare.
  const newest = versions.versions[versions.versions.length - 1];
  useEffect(() => {
    if (!live || !newest) {
      setLiveEdits(null);
      return;
    }
    let current = true;
    void live
      .queryServer({ cmd: "edit_history_get" })
      .then((body) => {
        const history = expectResult(body, "edit_history");
        if (current) setLiveEdits(editor.room.editsSince(history.entries, history.current, newest.rev));
      })
      .catch(() => {
        if (current) setLiveEdits(null);
      });
    return () => {
      current = false;
    };
  }, [live, newest, revision, editor]);

  const animations = useMemo(() => {
    if (!live) return [];
    try {
      return expectResult(live.query({ cmd: "clip_list" }), "clips").clips.map((c) => ({
        name: c.name,
        length: c.length,
        timestep: c.timestep,
      }));
    } catch {
      return [];
    }
  }, [live, revision]);

  const names = useMemo(() => {
    const named: Record<string, string> = {};
    if (!live) return named;
    const name = (node: string) => {
      if (named[node]) return;
      const info = live.nodeInfo(node);
      if (info) named[node] = info.name;
    };
    for (const thread of known.review.threads)
      for (const comment of thread.comments)
        for (const node of comment.place?.spot?.parts ?? comment.place?.parts ?? []) name(node);
    const run = checks?.run;
    if (run)
      for (const problem of [
        ...(run.rest?.problems ?? []),
        ...run.seams.problems,
        ...(run.motion?.problems ?? []),
      ])
        for (const node of problem.parts ?? []) name(node);
    return named;
  }, [live, known.review, revision, checks]);

  const working = useMemo<RoomWorking>(
    () => ({
      animations,
      held: held
        ? {
            clip: held.ref,
            title: held.title,
            note: held.note,
            end: held.end,
            timestep: held.timestep,
            camera: held.camera,
            voice: held.voice,
          }
        : null,
      at: at ? { frame: at.frame, time: at.time, playing: at.playing, clip_camera: at.clipCamera } : null,
      settings,
      looking: looking ?? null,
      focused: review?.focused ?? null,
      manual,
      shown: compare ? null : (shownVersion ?? null),
      compare: compare
        ? {
            a: compare.a,
            b: compare.b,
            ready: [!!(panes[0]?.session ?? panes[0]?.drawing), !!(panes[1]?.session ?? panes[1]?.drawing)],
            layout: compare.layout,
            flip: compare.flip,
            camera: compare.camera,
            pose: compare.pose,
            time: compare.time,
          }
        : null,
      live_edits: liveEdits,
      changed: changed ?? null,
      all_changes: allChanges,
      checks: checks?.run ?? null,
      checks_open: checksOpen ?? null,
      detail: detail ?? null,
      drawing: drawing !== undefined,
      names,
    }),
    [animations, held, at, settings, looking, review?.focused, manual, compare, shownVersion, panes, liveEdits, changed, allChanges, checks, checksOpen, detail, drawing, names],
  );
  const show = useMemo(() => editor.room.show(known, working), [editor, known, working]);
  const showNow = useLatest(show);

  const state = useMemo<RoomState | undefined>(() => {
    if (!live) return undefined;
    const guard = (work: () => void) => {
      try {
        work();
      } catch (cause) {
        fail.current(cause);
      }
    };
    return {
      live,
      show,
      instrument,
      chooseInstrument(next) {
        // Posing by hand takes the puppet back from a clip holding it.
        if (next === "pose") {
          for (const session of holding.current) session.releaseClip();
          holding.current = [];
          setHeld(undefined);
        }
        setInstrument(next);
      },
      panes,
      compare,
      shown,
      at,
      clipCamera: at?.camera ?? undefined,
      busy: pending > 0,
      connecting,
      setConnecting,
      hold: (ref) => run(() => hold(ref)),
      playRoundClip: (clip) =>
        run(async () => {
          await hold({ review: clip });
          playNow();
        }),
      release() {
        for (const session of holding.current) session.releaseClip();
        holding.current = [];
        setHeld(undefined);
      },
      toggle: () => guard(() => (readAt()?.playing ? pauseNow() : playNow())),
      play: () => guard(playNow),
      pause: () => guard(pauseNow),
      step: (frames) =>
        guard(() => {
          const now = readAt();
          if (now) each((session) => session.pauseClipOn(Math.max(0, now.frame + frames)));
        }),
      seek: (seconds) => guard(() => seekNow(seconds)),
      setSpeed: (speed) =>
        guard(() => {
          settingsNow.current = { ...settingsNow.current, speed };
          setSettings(settingsNow.current);
          const now = readAt();
          if (now?.playing) each((session) => session.playClipFrom(now.time, SPEEDS[speed]));
        }),
      setLoop: (looping) => guard(() => setLoopNow(looping)),
      setClipCamera: (mine) =>
        guard(() => {
          settingsNow.current = { ...settingsNow.current, camera: mine ? "mine" : "clip" };
          setSettings(settingsNow.current);
          const clip = heldNow.current;
          if (clip) each((session) => session.setClipCamera(!mine && clip.camera));
        }),
      press: (seconds) =>
        guard(() => {
          const clip = heldNow.current;
          if (!clip) return;
          dragStart.current = Math.min(Math.max(seconds, 0), clip.end);
          seekNow(dragStart.current);
        }),
      drag: (seconds) =>
        guard(() => {
          const clip = heldNow.current;
          const start = dragStart.current;
          if (!clip || start === undefined) return;
          const span = editor.room.draggedSpan(start, seconds, clip.end, clip.timestep);
          if (!span) return;
          settingsNow.current = { ...settingsNow.current, span, looping: "span" };
          setSettings(settingsNow.current);
          each((session) => session.seekClip(Math.min(Math.max(seconds, 0), clip.end)));
        }),
      releasePress: () =>
        guard(() => {
          const start = dragStart.current;
          dragStart.current = undefined;
          const span = settingsNow.current.span;
          if (start === undefined || !span) return;
          if ((span[0] === start || span[1] === start) && settingsNow.current.looping === "span") setLoopNow("span");
        }),
      clearSpan: () => guard(clearSpanNow),
      openMarker: (thread, comment) =>
        guard(() => {
          const marker = showNow.current.timeline.transport?.markers.find(
            (m) => m.thread === thread && m.comment === comment,
          );
          if (!marker) return;
          if (marker.to !== null) loopSpan(marker.from, marker.to);
          else {
            pauseNow();
            seekNow(marker.from);
          }
          review?.focus(thread);
        }),
      commentHere: (camera) =>
        guard(() => {
          const now = readAt();
          if (!settingsNow.current.span && now?.playing) pauseNow();
          const place = placeNow(camera);
          review?.compose({ kind: "model" }, place);
        }),
      spotAt(session, world, camera) {
        const clip = heldNow.current;
        const now = atNow.current;
        if (!clip || !("review" in clip.ref) || instrument !== "clip" || !now || now.playing) return false;
        const front = session.pickNode(world[0], world[1]);
        if (!front) return false;
        try {
          const place = placeNow(camera);
          place.spot = { min: world, max: world, parts: [front] };
          const target: ReviewTarget = { kind: "node", node: front };
          review?.compose(target, place);
          return true;
        } catch (cause) {
          fail.current(cause);
          return false;
        }
      },
      showPlace: (thread, comment) =>
        run(async () => {
          const found = knownNow.current.review.threads
            .find((t) => t.thread === thread)
            ?.comments.find((c) => c.comment === comment);
          const place = found?.place;
          if (!place) throw new Error("That comment names no place.");
          if (place.compare !== null && place.compare !== undefined && !manual) {
            const a: Side = { version: place.compare };
            const b: Side = found.version !== null && found.version !== undefined ? { version: found.version } : "live";
            if (!sameSide(a, b)) compareSidesNow(a, b);
          }
          await playPlace(place);
          review?.focus(thread);
        }),
      showCheck: (index) =>
        run(async () => {
          const runOf = checks?.run;
          if (!runOf) throw new Error("No checks were kept for that round.");
          const shownCheck = editor.room.check(runOf, index);
          if (shownCheck.clip) {
            if (!sameClip(heldNow.current?.ref, shownCheck.clip)) await hold(shownCheck.clip);
            clearSpanNow();
            pauseNow();
            seekNow(shownCheck.problem.time ?? 0);
            setInstrument("clip");
          } else {
            for (const session of holding.current) session.releaseClip();
            holding.current = [];
            setHeld(undefined);
            const target = targetsNow.current[0] ?? live;
            for (const control of shownCheck.problem.controls ?? []) target.setControl(control.name, control.value);
            for (const param of shownCheck.problem.params ?? []) target.setParam(param.param, param.value);
          }
          setCameraAsk((was) => ({ camera: shownCheck.camera, n: (was?.n ?? 0) + 1 }));
        }),
      setVerdict: (clip, verdict) =>
        run(async () => {
          const write = editor.room.verdict(knownNow.current, clip, verdict);
          if (write.kind === "reply")
            await sendAuthored({
              cmd: "review_comment_add",
              thread: write.thread,
              author: person(reviewer),
              body: write.body,
              images: [],
            });
          else
            await sendAuthored({
              cmd: "review_thread_add",
              target: { kind: "model" },
              author: person(reviewer),
              body: write.body,
              pose: [],
              images: [],
              place: write.place,
            });
        }),
      lookAtOption: (comment, version) =>
        run(async () => {
          const question = knownNow.current.review.threads
            .flatMap((t) => t.comments)
            .find((c) => c.comment === comment && (c.options?.length ?? 0) > 0);
          if (!question) throw new Error("That comment asks nothing.");
          const options = question.options ?? [];
          const before = looking && looking[0] === comment ? looking[1] : undefined;
          const sides = editor.room.option(options, version, before);
          if (sides) {
            const [a, b, which] = sides;
            compareSidesNow({ version: a }, { version: b });
            setCompare((was) => (was ? { ...was, focus: which, flip: which } : was));
          } else holdVersionNow(version);
          setLooking([comment, version]);
          const place = question.place;
          if (place?.moment) {
            await playPlace(place);
            if (place.moment.to === null || place.moment.to === undefined) {
              setLoopNow("whole");
              playNow();
            }
          }
        }),
      pick: (thread, version) =>
        run(async () => {
          await sendAuthored({
            cmd: "review_comment_add",
            thread,
            author: person(reviewer),
            body: editor.room.pickBody(version),
            images: [],
            version,
          });
        }),
      showAllChanges: setAllChanges,
      showRoundDetail(open) {
        const version = showNow.current.card?.version;
        if (version !== undefined) setDetail([version, open]);
      },
      showCheckDetails(open) {
        setChecksOpen(open ? showNow.current.card?.version : undefined);
      },
      compareWithDrawing: () =>
        guard(() => {
          const version = showNow.current.card?.version;
          const rest: Side = version === undefined ? "live" : { version };
          compareSidesNow(rest, "drawing", "side_by_side");
          setCompare((was) => (was ? { ...was, focus: "A", flip: "A" } : was));
          for (const session of holding.current) session.releaseClip();
          holding.current = [];
          setHeld(undefined);
          for (const session of [live, ...targetsNow.current]) session.clearInputs();
          const run = checks?.version === version ? (checks?.run ?? null) : null;
          const center = editor.room.restCenter(run);
          // One drawing pixel to a pixel of the screen.
          const height = stageHeight > 0 ? stageHeight : 1024;
          setCameraAsk((was) => ({ camera: { center, height }, n: (was?.n ?? 0) + 1, keep: true }));

        }),
      setStageHeight,

      setViewMode: (mode) =>
        guard(() => {
          if (mode === "live") {
            setCompare(undefined);
            setShownVersion(undefined);
          } else if (mode === "version") {
            if (shownVersion !== undefined && !compare) return;
            const fromCompare = compare
              ? [compare.a, compare.b].find((side): side is { version: number } => typeof side === "object")?.version
              : undefined;
            const version = fromCompare ?? knownNow.current.versions[knownNow.current.versions.length - 1]?.version;
            if (version === undefined) throw new Error("Save a version to hold it or compare it.");
            holdVersionNow(version);
          } else {
            if (compare) return;
            const sides: [Side, Side] | null =
              shownVersion !== undefined
                ? [{ version: shownVersion }, "live"]
                : editor.room.compareDefault(knownNow.current, liveEdits === 0);
            if (!sides) throw new Error("Save a version to hold it or compare it.");
            compareSidesNow(sides[0], sides[1], "side_by_side");
          }
        }),
      holdVersion: (version) => guard(() => holdVersionNow(version)),
      backToLive() {
        setCompare(undefined);
        setShownVersion(undefined);
      },
      compareSides: (a, b, layout) => guard(() => compareSidesNow(a, b, layout)),
      compareFromStrip: (dragged, onto) =>
        guard(() => {
          const [a, b] = editor.room.inOrder(dragged, onto);
          compareSidesNow(a, b);
        }),
      setSide: (which, side) =>
        guard(() => {
          if (!compare) return;
          const other = which === "A" ? compare.b : compare.a;
          // Choosing the other side's swaps the two.
          if (sameSide(other, side)) {
            const mine = which === "A" ? compare.a : compare.b;
            setCompare({ ...compare, a: which === "A" ? side : mine, b: which === "A" ? mine : side });
          } else setCompare({ ...compare, ...(which === "A" ? { a: side } : { b: side }) });
        }),
      setLayout: (layout) => setCompare((was) => (was ? { ...was, layout } : was)),
      setLink: (link, on) => setCompare((was) => (was ? { ...was, [link]: on } : was)),
      flip: () =>
        guard(() => {
          if (!compare || compare.layout !== "flip")
            throw new Error("Flip shows one side at a time; choose the Flip layout first.");
          const next: Which = compare.flip === "A" ? "B" : "A";
          setCompare({ ...compare, flip: next, focus: next });
        }),
      setWipe: (share) => setCompare((was) => (was ? { ...was, wipe: Math.min(1, Math.max(0, share)) } : was)),
      focusSide: (which) => setCompare((was) => (was && was.focus !== which ? { ...was, focus: which } : was)),
      cameraAsk,
      async attachFrames(session, viewport, captureHere) {
        const asks = editor.room.frames(knownNow.current, session.id, viewport);
        const problems: string[] = [];
        for (const { ask, draws, problem } of asks) {
          try {
            const images: number[] = [];
            for (const draw of draws) {
              const png = await drawFrame(session, draw.command, draw.fallback, captureHere ?? capture);
              images.push((await session.addReviewImage(png)).image);
            }
            const kept = knownNow.current.review.threads
              .find((t) => t.thread === ask.thread)
              ?.comments.find((c) => c.comment === ask.comment)?.images ?? [];
            await session.sendReview({
              cmd: "review_comment_edit",
              thread: ask.thread,
              comment: ask.comment,
              body: ask.body,
              images: [...kept.map((image) => image.image), ...images],
            });
          } catch (cause) {
            const why = cause instanceof Error ? cause.message : String(cause);
            problems.push(`${problem}: ${why}`);
          }
        }
        if (problems.length) fail.current(new Error(problems.join(" ")));
      },
    };
    // The actions read the newest state through refs; these are what a render shows.
  }, [live, show, instrument, panes, compare, shown, at, pending, connecting, cameraAsk, checks, looking, shownVersion, liveEdits, manual, reviewer, review, editor, capture, stageHeight]);


  return <RoomContext.Provider value={state}>{children}</RoomContext.Provider>;
}

/**
 * One frame, sheet or nudge a comment names, drawn by the host; an editor
 * in this tab draws none, so the view on show is captured in place of a
 * frame. A nudge cannot be captured.
 */
async function drawFrame(
  session: Session,
  command: FrameDraw["command"],
  fallback: FrameDraw["fallback"],
  capture: (() => Promise<Blob>) | undefined,
): Promise<Uint8Array> {
  const ask = async (render: FrameDraw["command"]): Promise<Uint8Array> => {
    const { session: _session, ...rest } = render as { session?: number } & Record<string, unknown>;
    const reply = await session.queryServerWith(rest as Parameters<Session["queryServerWith"]>[0]);
    if (!reply.payload) throw new Error("the host drew no picture");
    return reply.payload;
  };
  try {
    return await ask(command);
  } catch (first) {
    if (fallback) {
      try {
        return await ask(fallback);
      } catch {
        // Neither drew; the capture below may still.
      }
    }
    if (!capture || command.cmd !== "clip_render") throw first;
    return new Uint8Array(await (await capture()).arrayBuffer());
  }
}
