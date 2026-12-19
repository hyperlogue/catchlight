/**
 * The editor demo's replay of a recorded authoring session: a caption line
 * saying who does what, and a transport to play, pause, step and restart.
 * Between beats the room is the visitor's own; what they do stays here.
 */

import type { Editor, ResponseBody, Session } from "@catchlight/editor-core";
import { useRoom } from "@catchlight/editor-web";
import type { RoomState } from "@catchlight/editor-web";
import { useEffect, useRef, useSyncExternalStore } from "react";

import { beats, caption, dwell, Replayer } from "./replay.js";
import type { Beat, Names, Recording } from "./replay.js";

export interface ReplayState {
  /** Beats sent so far. */
  applied: number;
  playing: boolean;
  busy: boolean;
  /** Counts up each time the session starts over, so the editor mounts afresh. */
  generation: number;
  problem: string | undefined;
}

export class Replay {
  readonly beats: Beat[];
  readonly #editor: Editor;
  readonly #open: () => Promise<Session>;
  #session: Session | undefined;
  #replayer: Replayer;
  #state: ReplayState = { applied: 0, playing: false, busy: false, generation: 0, problem: undefined };
  #listeners = new Set<() => void>();
  #timer: ReturnType<typeof setTimeout> | undefined;
  /** Counts restarts, so a beat still being sent to the old session stops. */
  #epoch = 0;

  constructor(recording: Recording, editor: Editor, open: () => Promise<Session>) {
    this.beats = beats(recording);
    this.#editor = editor;
    this.#open = open;
    this.#replayer = this.#fresh();
  }

  #fresh(): Replayer {
    return new Replayer(async (command) => (await this.#editor.sendWith(command)).body as ResponseBody);
  }

  get state(): ReplayState {
    return this.#state;
  }

  get session(): Session | undefined {
    return this.#session;
  }

  get replayer(): Replayer {
    return this.#replayer;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  getState = (): ReplayState => this.#state;

  #set(change: Partial<ReplayState>): void {
    this.#state = { ...this.#state, ...change };
    for (const listener of [...this.#listeners]) listener();
  }

  /** Opens the model the session started from. */
  async begin(): Promise<Session> {
    this.#session = await this.#open();
    return this.#session;
  }

  get done(): boolean {
    return this.#state.applied >= this.beats.length;
  }

  /** Sends the next beat's commands. */
  async next(): Promise<void> {
    const session = this.#session;
    if (this.#state.busy || this.done || !session) return;
    clearTimeout(this.#timer);
    const epoch = this.#epoch;
    this.#set({ busy: true, problem: undefined });
    const beat = this.beats[this.#state.applied]!;
    try {
      for (const event of beat.events) {
        await this.#replayer.apply(event, session.id);
        if (epoch !== this.#epoch) return;
      }
      this.#set({ busy: false, applied: this.#state.applied + 1 });
    } catch (cause) {
      if (epoch !== this.#epoch) return;
      this.#set({ busy: false, playing: false, problem: cause instanceof Error ? cause.message : String(cause) });
      return;
    }
    this.#schedule();
  }

  /** While playing, the next beat once this one has been read. */
  #schedule(): void {
    clearTimeout(this.#timer);
    if (!this.#state.playing) return;
    if (this.done) {
      this.#set({ playing: false });
      return;
    }
    const shown = this.#state.applied - 1;
    const wait = shown < 0 ? 1200 : dwell(this.captionOf(shown), this.beats[shown]!.focus);
    this.#timer = setTimeout(() => void this.next(), wait);
  }

  play(): void {
    if (this.done) return;
    this.#set({ playing: true });
    if (!this.#state.busy) this.#schedule();
  }

  pause(): void {
    clearTimeout(this.#timer);
    if (this.#state.playing) this.#set({ playing: false });
  }

  /** Back to the model as the session found it, playing from the start. */
  async restart(): Promise<void> {
    clearTimeout(this.#timer);
    const old = this.#session;
    this.#epoch += 1;
    this.#set({ busy: true, playing: false, applied: 0, problem: undefined });
    this.#replayer = this.#fresh();
    try {
      if (old) await this.#editor.closeSession(old.id, { force: true });
      this.#session = await this.#open();
      this.#set({ busy: false, playing: true, generation: this.#state.generation + 1 });
      this.#schedule();
    } catch (cause) {
      this.#set({ busy: false, problem: cause instanceof Error ? cause.message : String(cause) });
    }
  }

  names(): Names {
    const session = this.#session;
    return {
      clip: (recorded) => {
        const id = this.#replayer.id("clip", recorded);
        return session?.getReviewClips().find((clip) => clip.clip === id)?.title;
      },
      part: (node) => session?.nodeInfo(node)?.name,
    };
  }

  captionOf(index: number): string {
    return caption(this.beats[index]!, this.names());
  }
}

const READY_WAIT_MS = 8000;

/**
 * Focusing a comment scrolls the review to it; on a phone, where the room
 * scrolls as one column, the character goes off screen, so bring it back.
 */
function revealStage(): void {
  if (!matchMedia("(max-width: 600px)").matches) return;
  setTimeout(() => {
    document.querySelector("[data-catchlight-room-main]")?.scrollIntoView({ block: "end" });
  }, 400);
}

/** Puts the beat's clip, option or comment on the room once the room has it. */
function useFocus(replay: Replay, state: ReplayState): void {
  const room = useRoom();
  const roomNow = useRef(room);
  roomNow.current = room;
  // The newest beat with a focus: a beat without one, stepped to before the
  // room has caught up, must not cancel the focus still waiting for it.
  let focused = state.applied - 1;
  while (focused >= 0 && replay.beats[focused]!.focus.kind === "none") focused -= 1;
  useEffect(() => {
    const beat = replay.beats[focused];
    if (!beat || beat.focus.kind === "none") return;
    const { focus } = beat;
    const ids = replay.replayer;
    let live = true;
    const started = Date.now();
    /** What puts the focus on the room, once the room lists what it names. */
    const action = (now: RoomState): (() => Promise<void>) | undefined => {
      const { show } = now;
      if (focus.kind === "play") {
        const clip = ids.id("clip", focus.clip);
        const listed = show.timeline.list.groups.some((group) =>
          group.clips.some((item) => "review" in item.clip && item.clip.review === clip),
        );
        // Looped, so the clip still plays on the character through the beats that follow.
        return listed
          ? async () => {
              await now.playRoundClip(clip);
              now.setLoop("whole");
            }
          : undefined;
      }
      if (focus.kind === "option") {
        const comment = ids.id("comment", focus.comment);
        const asked = show.card?.questions.some((question) => question.comment === comment);
        return asked ? () => now.lookAtOption(comment, ids.id("version", focus.version)) : undefined;
      }
      const thread = ids.id("thread", focus.thread);
      const comment = ids.id("comment", focus.comment);
      if (!show.places.some((place) => place.thread === thread && place.comment === comment)) return undefined;
      return async () => {
        // A comment made on what was shown then, not on a compare left open since.
        if (!focus.compare && now.compare) now.backToLive();
        await now.showPlace(thread, comment);
      };
    };
    const compares = focus.kind === "option" || (focus.kind === "place" && focus.compare);
    let acted = false;
    const tryFocus = (): void => {
      if (!live) return;
      const now = roomNow.current;
      const act = now && !now.busy ? action(now) : undefined;
      if (act && !acted) {
        acted = true;
        void act().then(revealStage);
        if (!compares) return;
      } else if (act && now!.compare && now!.panes.length === 2 && now!.panes.every((pane) => pane.session || pane.drawing)) {
        // The sides of a compare open after it starts: put the moment on them again once they are.
        void act().then(revealStage);
        return;
      }
      if (Date.now() - started < READY_WAIT_MS) setTimeout(tryFocus, 100);
    };
    tryFocus();
    return () => {
      live = false;
    };
  }, [replay, focused, state.generation]);
}

/** The visitor reaching into the room while it plays pauses the replay. */
function usePauseOnTouch(replay: Replay): void {
  useEffect(() => {
    const touched = (event: PointerEvent): void => {
      const target = event.target as Element | null;
      if (!target?.closest(".catchlight") || target.closest("[data-replay]")) return;
      replay.pause();
    };
    document.addEventListener("pointerdown", touched, true);
    return () => document.removeEventListener("pointerdown", touched, true);
  }, [replay]);
}

export function useReplay(replay: Replay): ReplayState {
  return useSyncExternalStore(replay.subscribe, replay.getState, replay.getState);
}

function clock(seconds: number): string {
  const whole = Math.round(seconds);
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
}

export function ReplayBar({ replay }: { replay: Replay }) {
  const state = useReplay(replay);
  useFocus(replay, state);
  usePauseOnTouch(replay);
  const total = replay.beats.length;
  const shown = state.applied - 1;
  const beat = replay.beats[shown];
  const done = state.applied >= total;
  const text = beat
    ? replay.captionOf(shown)
    : "A recorded session: an agent builds the character in rounds of review clips, and you direct it.";
  const who = beat ? (beat.who === "agent" ? "Agent" : "You") : "Replay";
  const hint = state.problem
    ? `Could not replay that step: ${state.problem}`
    : done
      ? "That is the whole session. Look around, or restart it. What you do stays in this tab."
      : state.playing
        ? beat?.activity && beat.who === "agent"
          ? `The agent’s status: ${beat.activity}`
          : "Recorded with a real agent and editor; replayed here in your browser."
        : state.applied === 0
          ? "Press Play to watch it, or step through it. Recorded with a real agent; replayed in your browser."
          : "Paused. The room is yours: play a clip, scrub, compare or comment. What you do stays in this tab.";
  return (
    <section className="replay" data-replay="" data-who={beat?.who ?? "none"} aria-label="Recorded session">
      <div className="replay-transport">
        <button
          type="button"
          data-replay-play=""
          onClick={() => (state.playing ? replay.pause() : done ? void replay.restart() : replay.play())}
          disabled={state.busy && !state.playing}
        >
          {state.playing ? "Pause" : done ? "Replay" : state.applied === 0 ? "Play" : "Resume"}
        </button>
        <button
          type="button"
          data-replay-next=""
          onClick={() => {
            replay.pause();
            void replay.next();
          }}
          disabled={state.busy || done}
        >
          Next step
        </button>
        <button type="button" data-replay-restart="" onClick={() => void replay.restart()} disabled={state.busy && state.applied === 0}>
          Restart
        </button>
        <span className="replay-count" data-replay-count="">
          {Math.max(0, state.applied)} / {total}
          {beat ? <small> · {clock(beat.events[0]!.at)} into the session</small> : null}
        </span>
      </div>
      <p className="replay-caption" aria-live="polite">
        <strong data-replay-who="">{who}</strong>
        <span data-replay-caption="">{text}</span>
      </p>
      <p className="replay-hint" data-replay-hint="">
        {state.busy ? "The editor in this tab is applying the step…" : hint}
      </p>
    </section>
  );
}
