/**
 * The review room's unstyled parts. Each shows what the room's rules worked
 * out (`RoomShow`, from Rust) and reports what the person pressed; none
 * keeps state of its own beyond a drag in progress.
 */

import type {
  BriefInfo,
  ClipItem,
  ClipRef,
  CompareBar as CompareBarView,
  CompareLayout,
  ConnectCard as ConnectCardView,
  Link,
  Looping,
  RoundCard as RoundCardView,
  RoundsStrip as RoundsStripView,
  Side,
  Speed,
  Timeline,
  Transport,
  Verdict,
  ViewMode,
  Which,
} from "@catchlight/editor-core";
import { useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent, ReactNode } from "react";

import { Icon, IconButton } from "./controls.js";
import type { IconName } from "./controls.js";

/** The Manual mode switch in the top bar: off, the person only reviews. */
export function ManualSwitch({ on, onChange }: { on: boolean; onChange: (on: boolean) => void }) {
  return (
    <label
      data-catchlight-manual-switch=""
      data-on={on ? "" : undefined}
      title={
        on
          ? "Edits you make by hand are drafted as comments for your agent. Turn off to review only."
          : "Turn on to edit the model by hand. Your agent hears what you changed."
      }
    >
      <input type="checkbox" role="switch" checked={on} onChange={(e) => onChange(e.currentTarget.checked)} />
      <i aria-hidden="true" />
      <span>Manual mode</span>
    </label>
  );
}

/** Every saved version, the accepted one ticked, Live last. Drag one onto another to compare. */
export function RoundsStrip({
  strip,
  onHold,
  onLive,
  onCompare,
}: {
  strip: RoundsStripView;
  onHold: (version: number) => void;
  onLive: () => void;
  onCompare: (a: Side, b: Side) => void;
}) {
  const drop = (onto: Side) => ({
    onDragOver: (e: React.DragEvent) => {
      if (e.dataTransfer.types.includes("application/x-catchlight-version")) e.preventDefault();
    },
    onDrop: (e: React.DragEvent) => {
      const dragged = Number(e.dataTransfer.getData("application/x-catchlight-version"));
      if (!Number.isFinite(dragged)) return;
      e.preventDefault();
      const side: Side = { version: dragged };
      if (typeof onto === "string" || onto.version !== dragged) onCompare(side, onto);
    },
  });
  return (
    <nav data-catchlight-rounds="" aria-label="Rounds">
      {strip.empty && <span data-catchlight-rounds-empty="">{strip.empty}</span>}
      {strip.chips.map((chip) => (
        <button
          key={chip.version}
          type="button"
          draggable
          data-catchlight-round-chip=""
          data-by={chip.by}
          data-accepted={chip.accepted ? "" : undefined}
          aria-pressed={chip.selected}
          title={chip.title}
          onClick={() => onHold(chip.version)}
          onDragStart={(e) => e.dataTransfer.setData("application/x-catchlight-version", String(chip.version))}
          {...drop({ version: chip.version })}
        >
          {chip.by === "agent" && <Icon name="spark" width="11" height="11" />}
          {chip.label}
          {chip.accepted && <Icon name="check" width="11" height="11" />}
          {chip.side && <b data-catchlight-side="">{chip.side}</b>}
        </button>
      ))}
      <button
        type="button"
        data-catchlight-round-chip=""
        data-live=""
        aria-pressed={strip.live.selected}
        title={strip.live.title}
        onClick={onLive}
        {...drop("live")}
      >
        {strip.live.label}
        {strip.live.side && <b data-catchlight-side="">{strip.live.side}</b>}
      </button>
    </nav>
  );
}

/** Live, Version and Compare, over the viewport. */
export function ViewSwitch({
  buttons,
  onMode,
}: {
  buttons: ReadonlyArray<{ mode: ViewMode; label: string; title: string; active: boolean; enabled: boolean }>;
  onMode: (mode: ViewMode) => void;
}) {
  return (
    <div data-catchlight-view-switch="" role="radiogroup" aria-label="View">
      {buttons.map((button) => (
        <button
          key={button.mode}
          type="button"
          role="radio"
          aria-checked={button.active}
          data-active={button.active ? "" : undefined}
          disabled={!button.enabled}
          title={button.title}
          onClick={() => onMode(button.mode)}
        >
          {button.label}
        </button>
      ))}
    </div>
  );
}

const LAYOUT_ICONS: Record<string, IconName> = { panel: "panel", composite: "composite", history: "history" };

/** The compare bar: each side's choice, the layouts and what is linked. */
export function CompareBar({
  bar,
  onSide,
  onLayout,
  onLink,
  onFlip,
}: {
  bar: CompareBarView;
  onSide: (which: Which, side: Side) => void;
  onLayout: (layout: CompareLayout) => void;
  onLink: (link: Link, on: boolean) => void;
  onFlip: () => void;
}) {
  return (
    <div data-catchlight-compare-bar="">
      {bar.sides.map((side) => (
        <label key={side.which} data-catchlight-compare-side={side.which} title={side.title}>
          <span>{side.which}</span>
          <select
            aria-label={`Side ${side.which}`}
            value={JSON.stringify(side.side)}
            onChange={(e) => onSide(side.which, JSON.parse(e.currentTarget.value) as Side)}
          >
            {side.choices.map((choice) => (
              <option key={JSON.stringify(choice.side)} value={JSON.stringify(choice.side)}>
                {choice.label}
              </option>
            ))}
          </select>
        </label>
      ))}
      <div data-catchlight-compare-layouts="" role="radiogroup" aria-label="Layout">
        {bar.layouts.map((layout) => (
          <button
            key={layout.layout}
            type="button"
            role="radio"
            aria-checked={layout.active}
            data-active={layout.active ? "" : undefined}
            title={layout.title}
            onClick={() => onLayout(layout.layout)}
          >
            <Icon name={LAYOUT_ICONS[layout.icon] ?? "panel"} width="14" height="14" />
            {layout.label}
          </button>
        ))}
      </div>
      <div data-catchlight-compare-links="" aria-label="Linked">
        <small>Linked</small>
        {bar.links.map((link) => (
          <button
            key={link.link}
            type="button"
            aria-pressed={link.on}
            data-active={link.on ? "" : undefined}
            title={link.title}
            onClick={() => onLink(link.link, !link.on)}
          >
            {link.label}
          </button>
        ))}
      </div>
      {bar.flip && (
        <button type="button" data-catchlight-compare-flip="" title={bar.flip.title} onClick={onFlip}>
          {bar.flip.label}
        </button>
      )}
    </div>
  );
}

/** The round card: the agent's newest round, its clips with verdicts, what changed, checks and questions. */
export function RoundCard({
  card,
  busy,
  onPlay,
  onVerdict,
  onMore,
  onCheck,
  onCheckDetails,
  onCompareWithDrawing,
  onDetail,
  onOption,
  onPick,
}: {
  card: RoundCardView;
  busy: boolean;
  onPlay: (clip: number) => void;
  onVerdict: (clip: number, verdict: Verdict) => void;
  onMore: (all: boolean) => void;
  onCheck: (index: number) => void;
  onCheckDetails: (open: boolean) => void;
  onCompareWithDrawing: () => void;
  onDetail: (open: boolean) => void;
  onOption: (comment: number, version: number) => void;
  onPick: (thread: number, version: number) => void;
}) {
  const changed = card.detail ? card.changed : null;
  const checks = card.checks;
  const compare = checks?.groups.find((group) => group.compare)?.compare;
  return (
    <section data-catchlight-round-card="" aria-label={card.heading}>
      <header>
        <Icon name="film" width="14" height="14" />
        <strong>{card.heading}</strong>
        <small>{card.by}</small>
      </header>
      {card.detail && card.summary && <p data-catchlight-round-summary="">{card.summary}</p>}
      {changed && (
        <div data-catchlight-round-changed="">
          <h4>
            <Icon name="history" width="13" height="13" />
            {changed.heading}
          </h4>
          {changed.notes.map((note) => (
            <p key={note} data-catchlight-round-note="">
              {note}
            </p>
          ))}
          {changed.lines.length > 0 && (
            <ul>
              {changed.lines.map((line, at) => (
                <li key={at}>{line}</li>
              ))}
            </ul>
          )}
          {changed.note && <p data-catchlight-round-changed-note="">{changed.note}</p>}
          {changed.more && (
            <button type="button" data-catchlight-link="" onClick={() => onMore(changed.more!.all)}>
              {changed.more.label}
            </button>
          )}
        </div>
      )}
      {card.no_clips && <p data-catchlight-round-empty="">{card.no_clips}</p>}
      <ol data-catchlight-round-clips="">
        {card.clips.map((clip) => (
          <li key={clip.clip} data-catchlight-round-clip="" data-playing={clip.playing ? "" : undefined}>
            <button type="button" data-catchlight-round-play="" title={clip.play} onClick={() => onPlay(clip.clip)}>
              <Icon name="play" width="12" height="12" />
              <span>
                {clip.number}. {clip.title}
              </span>
              <small>{clip.length_text}</small>
            </button>
            <div data-catchlight-verdicts="" role="group" aria-label={`Verdict on ${clip.title}`}>
              {clip.buttons.map((button) => (
                <button
                  key={button.verdict}
                  type="button"
                  data-verdict={button.verdict}
                  aria-pressed={button.active}
                  data-active={button.active ? "" : undefined}
                  disabled={busy}
                  title={button.title}
                  onClick={() => onVerdict(clip.clip, button.verdict)}
                >
                  {button.label}
                </button>
              ))}
            </div>
            {clip.why && <small data-catchlight-verdict-why="">{clip.why}</small>}
          </li>
        ))}
      </ol>
      {checks && (
        <div data-catchlight-round-checks="" data-failed={checks.failed ? "" : undefined} data-open={checks.open ? "" : undefined}>
          <button
            type="button"
            data-catchlight-round-checks-line=""
            aria-expanded={checks.open}
            title={checks.title}
            onClick={() => onCheckDetails(!checks.open)}
          >
            <Icon name="check" width="12" height="12" />
            <span>{checks.line}</span>
            <small>{checks.toggle}</small>
          </button>
          {compare && (
            <button type="button" data-catchlight-link="" data-catchlight-compare-drawing="" onClick={onCompareWithDrawing}>
              <Icon name="composite" width="12" height="12" />
              {compare}
            </button>
          )}
          {checks.open &&
            checks.groups.map((group) => (
              <div key={group.check} data-catchlight-check-group={group.check} data-level={group.level}>
                <p>{group.line}</p>
                {group.problems.length > 0 && (
                  <ul>
                    {group.problems.map((problem) => (
                      <li key={problem.index} data-level={problem.level}>
                        <button type="button" data-catchlight-link="" title={problem.detail} onClick={() => onCheck(problem.index)}>
                          {problem.text}
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            ))}
        </div>
      )}
      <button type="button" data-catchlight-link="" data-catchlight-round-detail="" aria-expanded={card.detail} onClick={() => onDetail(!card.detail)}>
        {card.detail_toggle}
      </button>

      {card.questions.map((question) => (
        <div key={question.comment} data-catchlight-question="">
          <header>
            <Icon name="spark" width="13" height="13" />
            <strong>{question.author}</strong>
          </header>
          <p>{question.body}</p>
          {question.plays && <small>{question.plays}</small>}
          <div data-catchlight-question-options="">
            {question.options.map((option) => (
              <button
                key={option.version}
                type="button"
                data-catchlight-option={option.version}
                aria-pressed={option.looking}
                data-active={option.looking ? "" : undefined}
                data-picked={option.picked ? "" : undefined}
                title={option.title}
                onClick={() => onOption(question.comment, option.version)}
              >
                {option.label}
                {option.picked && <Icon name="check" width="11" height="11" />}
              </button>
            ))}
          </div>
          <button
            type="button"
            data-primary=""
            data-catchlight-pick=""
            disabled={question.pick.version === null || busy}
            title={question.pick.title}
            onClick={() => question.pick.version !== null && onPick(question.thread, question.pick.version)}
          >
            {question.pick.label}
          </button>
        </div>
      ))}
    </section>
  );
}

function clipKey(clip: ClipRef): string {
  return "review" in clip ? `review:${clip.review}` : `animation:${clip.animation}`;
}

function ClipRow({ item, onHold }: { item: ClipItem; onHold: (clip: ClipRef) => void }) {
  return (
    <li data-catchlight-clip-item="" data-selected={item.selected ? "" : undefined}>
      <button type="button" aria-pressed={item.selected} title={item.note ?? item.title} onClick={() => onHold(item.clip)}>
        <span>{item.title}</span>
        {item.comments > 0 && (
          <small data-catchlight-clip-comments="" title={`${item.comments} comments`}>
            <Icon name="comment" width="11" height="11" />
            {item.comments}
          </small>
        )}
        <small>{item.length_text}</small>
      </button>
    </li>
  );
}

/** The clip list, by round, then the model's animations. */
export function ClipList({ timeline, onHold }: { timeline: Timeline; onHold: (clip: ClipRef) => void }) {
  const { list } = timeline;
  return (
    <div data-catchlight-clip-list="">
      {list.empty && <p data-catchlight-clip-empty="">{list.empty}</p>}
      {list.groups.map((group) => (
        <section key={group.version ?? "none"} aria-label={group.heading}>
          <h4>{group.heading}</h4>
          <ul>
            {group.clips.map((item) => (
              <ClipRow key={clipKey(item.clip)} item={item} onHold={onHold} />
            ))}
          </ul>
        </section>
      ))}
      {list.animations.length > 0 && (
        <section aria-label="The model's animations">
          <h4>The model's animations</h4>
          <ul>
            {list.animations.map((item) => (
              <ClipRow key={clipKey(item.clip)} item={item} onHold={onHold} />
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}

export interface TransportActions {
  onToggle: () => void;
  onStep: (frames: number) => void;
  onSpeed: (speed: Speed) => void;
  onLoop: (looping: Looping) => void;
  onClearSpan: () => void;
  onPress: (seconds: number) => void;
  onDrag: (seconds: number) => void;
  onRelease: () => void;
  onMarker: (thread: number, comment: number) => void;
  onComment: () => void;
  onCamera: (mine: boolean) => void;
}

/** The held clip: play, pause, step, speed, loop, and the timeline with its span, ticks and comment markers. */
export function ClipTransport({ transport, actions }: { transport: Transport; actions: TransportActions }) {
  const track = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);
  const length = Math.max(transport.length, 1e-6);
  const at = (event: ReactPointerEvent): number => {
    const box = track.current?.getBoundingClientRect();
    if (!box || box.width <= 0) return 0;
    return Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)) * transport.length;
  };
  const share = (seconds: number) => `${(Math.min(Math.max(seconds / length, 0), 1) * 100).toFixed(3)}%`;
  return (
    <div data-catchlight-transport="" data-playing={transport.playing ? "" : undefined}>
      <header>
        <strong>{transport.title}</strong>
        {transport.note && <small>{transport.note}</small>}
        <button
          type="button"
          data-primary=""
          data-catchlight-comment-here=""
          title={transport.comment_title}
          onClick={actions.onComment}
        >
          <Icon name="comment" width="14" height="14" />
          {transport.comment}
        </button>
      </header>
      <div data-catchlight-transport-controls="">
        <IconButton
          icon={transport.playing ? "pause" : "play"}
          label={transport.play.title}
          data-catchlight-play=""
          aria-pressed={transport.play.active}
          onClick={actions.onToggle}
        />
        <button type="button" data-catchlight-step="back" title={transport.step_back.title} aria-label={transport.step_back.label} onClick={() => actions.onStep(-1)}>
          ‹
        </button>
        <button type="button" data-catchlight-step="forward" title={transport.step_forward.title} aria-label={transport.step_forward.label} onClick={() => actions.onStep(1)}>
          ›
        </button>
        <span data-catchlight-time="">{transport.time_text}</span>
        <small data-catchlight-frame="">{transport.frame_text}</small>
        <div data-catchlight-speeds="" role="radiogroup" aria-label="Speed">
          {transport.speeds.map((chip) => (
            <button
              key={chip.speed}
              type="button"
              role="radio"
              aria-checked={chip.active}
              data-active={chip.active ? "" : undefined}
              onClick={() => actions.onSpeed(chip.speed)}
            >
              {chip.label}
            </button>
          ))}
        </div>
        <div data-catchlight-loops="" role="radiogroup" aria-label="Loop">
          {transport.loops.map((chip) => (
            <button
              key={chip.looping}
              type="button"
              role="radio"
              aria-checked={chip.active}
              data-active={chip.active ? "" : undefined}
              disabled={!chip.enabled}
              title={chip.title}
              onClick={() => actions.onLoop(chip.looping)}
            >
              {chip.label}
            </button>
          ))}
        </div>
        {transport.camera && (
          <div data-catchlight-clip-camera="" role="radiogroup" title={transport.camera.title}>
            <button type="button" aria-pressed={transport.camera.camera === "clip"} onClick={() => actions.onCamera(false)}>
              {transport.camera.clip_label}
            </button>
            <button type="button" aria-pressed={transport.camera.camera === "mine"} onClick={() => actions.onCamera(true)}>
              {transport.camera.mine_label}
            </button>
          </div>
        )}
        {transport.silent && <small data-catchlight-silent="">{transport.silent}</small>}
      </div>
      <div
        ref={track}
        data-catchlight-track=""
        data-dragging={dragging ? "" : undefined}
        role="slider"
        aria-label="Clip time"
        aria-valuemin={0}
        aria-valuemax={transport.length}
        aria-valuenow={transport.time}
        aria-valuetext={transport.time_text}
        tabIndex={0}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.currentTarget.setPointerCapture?.(event.pointerId);
          setDragging(true);
          actions.onPress(at(event));
        }}
        onPointerMove={(event) => {
          if (dragging) actions.onDrag(at(event));
        }}
        onPointerUp={(event) => {
          if (!dragging) return;
          event.currentTarget.releasePointerCapture?.(event.pointerId);
          setDragging(false);
          actions.onRelease();
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowLeft") actions.onStep(-1);
          else if (event.key === "ArrowRight") actions.onStep(1);
          else return;
          event.preventDefault();
        }}
      >
        {transport.ticks.map((tick) => (
          <span key={tick.label} data-catchlight-tick="" style={{ left: share(tick.time) }}>
            {tick.label}
          </span>
        ))}
        {transport.span && (
          <i
            data-catchlight-span=""
            style={{ left: share(transport.span.from), width: share(transport.span.to - transport.span.from) }}
          />
        )}
        {transport.markers.map((marker) => (
          <button
            key={`${marker.thread}:${marker.comment}`}
            type="button"
            data-catchlight-marker={marker.to === null ? "moment" : "span"}
            data-state={marker.state}
            data-focused={marker.focused ? "" : undefined}
            title={marker.title}
            aria-label={`Comment: ${marker.title}`}
            style={{
              left: share(marker.from),
              ...(marker.to === null ? {} : { width: share(marker.to - marker.from) }),
            }}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => actions.onMarker(marker.thread, marker.comment)}
          />
        ))}
        <i data-catchlight-playhead="" style={{ left: share(transport.time) }} />
      </div>
      {transport.span && (
        <div data-catchlight-span-row="">
          <span>{transport.span.text}</span>
          <button type="button" onClick={actions.onClearSpan}>
            {transport.span.clear}
          </button>
        </div>
      )}
    </div>
  );
}

/** How the person attaches the coding agent they already use. */
export function ConnectCard({
  card,
  onClose,
  children,
}: {
  card: ConnectCardView;
  onClose: () => void;
  /** What the host adds, such as how this page reaches an editor. */
  children?: ReactNode;
}) {
  return (
    <section data-catchlight-connect-card="" aria-label={card.title}>
      <header>
        <strong>{card.title}</strong>
        <IconButton icon="close" label={card.close} onClick={onClose} />
      </header>
      <p>{card.text}</p>
      <CopyBlock block={card.skill} />
      <CopyBlock block={card.prompt} />
      {children}
      {card.door.length > 0 && (
        <dl data-catchlight-connect-door="">
          <dt>{card.door_heading}</dt>
          {card.door.map(([label, value]) => (
            <dd key={label}>
              <small>{label}</small> <code>{value}</code>
            </dd>
          ))}
        </dl>
      )}
      {card.taste && (
        <div data-catchlight-taste="">
          <h4>{card.taste.heading}</h4>
          <p>{card.taste.text || card.taste.empty}</p>
          <small>{card.taste.hint}</small>
        </div>
      )}
      <small data-catchlight-connect-footnote="">{card.footnote}</small>
    </section>
  );
}

function CopyBlock({ block }: { block: { heading: string; text: string; copy: string } }) {
  const [copied, setCopied] = useState(false);
  return (
    <div data-catchlight-copy-block="">
      <h4>{block.heading}</h4>
      <code>{block.text}</code>
      <button type="button" onClick={() => void navigator.clipboard?.writeText(block.text).then(() => setCopied(true))}>
        <Icon name={copied ? "check" : "duplicate"} width="13" height="13" />
        {copied ? "Copied" : block.copy}
      </button>
    </div>
  );
}

/** The character's brief, read only: what the agent was asked to make. */
export function BriefCard({ brief }: { brief: BriefInfo }) {
  return (
    <section data-catchlight-brief-card="" aria-label="Brief">
      <h3>Brief</h3>
      {brief.words ? <p>{brief.words}</p> : <p data-catchlight-brief-empty="">No words were given.</p>}
      <dl>
        {brief.art_name && (
          <>
            <dt>Art</dt>
            <dd>{brief.art_name}</dd>
          </>
        )}
        {brief.purpose && (
          <>
            <dt>For</dt>
            <dd>{String(brief.purpose).replaceAll("_", " ")}</dd>
          </>
        )}
        <dt>Image requests</dt>
        <dd>
          {brief.spent} of {brief.budget}
        </dd>
      </dl>
    </section>
  );
}
