/**
 * The review room, the Editor's default layout: the rounds the agent saved
 * across the top, the view in the middle with the Clip and Pose dock under
 * it, and the review down the right.
 */

import type { BriefInfo, Session } from "@catchlight/editor-core";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode, RefObject } from "react";

import {
  BriefCard,
  captureCanvas,
  ClipList,
  ClipTransport,
  CompareBar,
  ConnectCard,
  ManualSwitch,
  PoseDock,
  ReviewPanel,
  ReviewStatus,
  RoomStage,
  RoundCard,
  RoundsStrip,
  ViewSwitch,
  useEditor,
  useReview,
  useRoom,
} from "../lib/index.js";

const logoUrl = new URL("./logo.svg", import.meta.url).href;

export interface ReviewRoomProps {
  live: Session;
  title: string | undefined;
  agentConnect?: ((session: Session) => ReactNode) | undefined;
  onManual: (on: boolean) => void;
  onError: (cause: unknown) => void;
  /** Set to what attaches a comment's frames before the review is sent. */
  beforeSend: RefObject<((session: Session) => Promise<void>) | undefined>;
  /** The open models, to switch between and close. */
  tabs?: ReactNode;
  /** Across the room under its top bar. */
  banner?: ReactNode;
}

function useBrief(live: Session): BriefInfo | undefined {
  const [brief, setBrief] = useState<BriefInfo>();
  const review = useReview();
  const changed = review?.review;
  useEffect(() => {
    let current = true;
    void live
      .queryServer({ cmd: "brief_get" })
      .then((body) => {
        if (current && body.result === "brief") setBrief(body.brief ?? undefined);
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [live, changed]);
  return brief;
}

export function ReviewRoom({ live, title, agentConnect, onManual, onError, beforeSend, tabs, banner }: ReviewRoomProps) {
  const editor = useEditor();
  const room = useRoom();
  const review = useReview();
  const canvas = useRef<HTMLCanvasElement>(null);
  const cameras = useRef<import("@catchlight/editor-core").Camera[]>([]);
  const brief = useBrief(live);
  const [connecting, setConnecting] = useState(false);
  const capture = useCallback(() => captureCanvas(canvas.current), []);

  useEffect(() => {
    if (!room) return;
    beforeSend.current = (session) => {
      const box = canvas.current;
      const size: [number, number] = [box?.clientWidth || 640, box?.clientHeight || 480];
      return room.attachFrames(session, size, () => captureCanvas(canvas.current));
    };
    return () => {
      beforeSend.current = undefined;
    };
  }, [room, beforeSend]);

  const places = room?.show.places;
  const placeOf = useCallback(
    (thread: number, comment: number) =>
      places?.find((p) => p.thread === thread && p.comment === comment)?.chip,
    [places],
  );
  const placing = review?.placing;
  const placingLabel = useMemo(() => {
    const moment = placing?.moment;
    if (!moment) return undefined;
    const clip = live.getReviewClips().find((c) => c.clip === moment.clip);
    const at =
      moment.to === null || moment.to === undefined
        ? `${moment.from.toFixed(2)} s`
        : `${moment.from.toFixed(2)}–${moment.to.toFixed(2)} s`;
    const spot = placing.spot ? " · a spot" : "";
    return `${clip?.title ?? `Clip ${moment.clip}`} · ${at}${spot}`;
  }, [placing, live]);

  if (!room) return null;
  const { show } = room;
  const transport = show.timeline.transport;
  const comparing = room.compare;
  const connectCard = connecting && !agentConnect ? editor.room.connect(title, undefined) : undefined;

  return (
    <div data-catchlight-room="" data-busy={room.busy ? "" : undefined}>
      <header data-catchlight-room-bar="">
        <span data-catchlight-brand="">
          <img data-catchlight-logo="" src={logoUrl} alt="" width="20" height="20" />
          <span data-catchlight-wordmark="">catchlight</span>
        </span>
        {tabs ?? <strong data-catchlight-room-title="">{title ?? "Untitled"}</strong>}
        <RoundsStrip
          strip={show.strip}
          onHold={room.holdVersion}
          onLive={room.backToLive}
          onCompare={room.compareFromStrip}
        />
        <span data-catchlight-room-spacer="" />
        <ReviewStatus />
        <ManualSwitch on={false} onChange={onManual} />
      </header>
      {banner && <div data-catchlight-room-banner="">{banner}</div>}
      <main data-catchlight-room-main="">
        <div data-catchlight-room-viewbar="">
          {show.switch && <ViewSwitch buttons={show.switch.buttons} onMode={room.setViewMode} />}
          {show.compare && (
            <CompareBar
              bar={show.compare}
              onSide={room.setSide}
              onLayout={room.setLayout}
              onLink={room.setLink}
              onFlip={room.flip}
            />
          )}
        </div>
        <RoomStage
          canvas={canvas}
          onError={onError}
          onCameras={(next) => {
            cameras.current = next;
          }}
        />
        <section data-catchlight-room-dock="" aria-label="Instruments">
          <div data-catchlight-panel-tabs="" role="tablist">
            {(["clip", "pose"] as const).map((instrument) => (
              <button
                key={instrument}
                type="button"
                role="tab"
                aria-selected={room.instrument === instrument}
                data-active={room.instrument === instrument ? "" : undefined}
                onClick={() => room.chooseInstrument(instrument)}
              >
                {instrument === "clip" ? "Clip" : "Pose"}
              </button>
            ))}
          </div>
          {room.instrument === "clip" ? (
            <div data-catchlight-room-clip="">
              <ClipList timeline={show.timeline} onHold={(clip) => void room.hold(clip)} />
              {transport ? (
                <ClipTransport
                  transport={transport}
                  actions={{
                    onToggle: room.toggle,
                    onStep: room.step,
                    onSpeed: room.setSpeed,
                    onLoop: room.setLoop,
                    onClearSpan: room.clearSpan,
                    onPress: room.press,
                    onDrag: room.drag,
                    onRelease: room.releasePress,
                    onMarker: room.openMarker,
                    onComment: () => room.commentHere(cameras.current[comparing?.focus === "B" ? 1 : 0] ?? cameras.current[0]),
                    onCamera: room.setClipCamera,
                  }}
                />
              ) : (
                <p data-catchlight-room-pick="">{show.timeline.pick}</p>
              )}
            </div>
          ) : room.shown ? (
            <PoseDock
              session={room.shown}
              sessions={
                comparing?.pose
                  ? room.panes.flatMap((pane) => (pane.session ? [pane.session] : []))
                  : [room.shown]
              }
            />
          ) : null}
        </section>
      </main>
      <aside data-catchlight-room-rail="" aria-label="Review">
        <ReviewPanel
          session={live}
          connect={agentConnect?.(live)}
          capture={capture}
          placeOf={placeOf}
          onShowPlace={(thread, comment) => void room.showPlace(thread, comment)}
          placingLabel={placingLabel}
        >
          {!agentConnect && review?.phase === "absent" && !connecting && (
            <button type="button" data-catchlight-room-connect="" onClick={() => setConnecting(true)}>
              Connect an agent…
            </button>
          )}
          {connectCard && <ConnectCard card={connectCard} onClose={() => setConnecting(false)} />}
          {show.card && (
            <RoundCard
              card={show.card}
              busy={room.busy}
              onPlay={(clip) => void room.playRoundClip(clip)}
              onVerdict={(clip, verdict) => void room.setVerdict(clip, verdict)}
              onMore={room.showAllChanges}
              onCheck={(index) => void room.showCheck(index)}
              onCheckDetails={room.showCheckDetails}
              onCompareWithDrawing={room.compareWithDrawing}
              onDetail={room.showRoundDetail}
              onOption={(comment, version) => void room.lookAtOption(comment, version)}
              onPick={(thread, version) => void room.pick(thread, version)}
            />
          )}
          {brief && <BriefCard brief={brief} />}
        </ReviewPanel>
      </aside>
    </div>
  );
}
