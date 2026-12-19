/**
 * The review room's viewport: Live, a held version, or a compare's two sides
 * side by side, as a wipe or as a flip, with the camera linked when asked.
 * A click on a paused review clip leaves a spot; spots on show are drawn
 * over the frame.
 */

import type { Camera, Session, Which } from "@catchlight/editor-core";
import { useCallback, useEffect, useRef, useState } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent, RefObject } from "react";

import { screenAt } from "./camera.js";
import type { Size } from "./camera.js";
import { useReview } from "./review.js";
import type { RoomPane } from "./room.js";
import { useRoom } from "./room.js";
import { useViewportCamera, Viewport } from "./viewport.js";
import type { ViewportCamera, ViewportPointerEvent } from "./viewport.js";

/** Moved less than this many CSS pixels, a press is a click. */
const CLICK_SLOP = 4;

export interface RoomStageProps {
  /** The first pane's canvas, for captures. */
  canvas?: RefObject<HTMLCanvasElement | null>;
  onError: (cause: unknown) => void;
  /** Each pane's camera, A's first, as it changes. */
  onCameras?: (cameras: Camera[]) => void;
}

/** The spots to draw on a pane: the composer's, and those of the thread being read on the held clip. */
function useSpots(): Array<[number, number]> {
  const room = useRoom();
  const review = useReview();
  const held = room?.show.timeline.transport?.clip;
  if (!room || !review || !held || !("review" in held)) return [];
  const spots: Array<[number, number]> = [];
  const placing = review.placing;
  if (placing?.spot && placing.moment?.clip === held.review) spots.push(placing.spot.min);
  const focused = review.review.threads.find((t) => t.thread === review.focused);
  for (const comment of focused?.comments ?? [])
    if (comment.place?.spot && comment.place.moment?.clip === held.review) spots.push(comment.place.spot.min);
  return spots;
}

/**
 * The brief's drawing through the view's camera: one drawing pixel to a
 * world unit, centred on the origin, as the rest check lays it over the
 * world. A picture only; nothing poses or plays it.
 */
function DrawingPane({
  pane,
  view,
  style,
  label,
}: {
  pane: RoomPane;
  view: ViewportCamera;
  style: CSSProperties | undefined;
  label: string | undefined;
}) {
  const room = useRoom();
  const box = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<Size>({ width: 0, height: 0 });
  useEffect(() => {
    const node = box.current;
    if (!node) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setSize({ width: entry.contentRect.width, height: entry.contentRect.height });
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const drawing = pane.drawing!;
  const [left, top] = screenAt(view.camera, size, [-drawing.width / 2, drawing.height / 2]);
  const scale = size.height > 0 ? size.height / view.camera.height : 0;
  return (
    <div
      ref={box}
      data-catchlight-room-pane={pane.which ?? ""}
      data-catchlight-drawing-pane=""
      style={style}
      onPointerDownCapture={() => pane.which && room?.focusSide(pane.which)}
    >
      {size.height > 0 && (
        <img
          src={drawing.url}
          alt="The brief’s drawing"
          draggable={false}
          style={{ left, top, width: drawing.width * scale, height: drawing.height * scale }}
        />
      )}
      {label && <span data-catchlight-pane-label="">{label}</span>}
    </div>
  );
}

function Pane({
  pane,
  view,
  style,
  label,
  canvas,
  onError,
  refit,
}: {
  pane: RoomPane;
  view: ViewportCamera;
  style: CSSProperties | undefined;
  label: string | undefined;
  canvas?: RefObject<HTMLCanvasElement | null> | undefined;
  onError: (cause: unknown) => void;
  /** Puts back a camera asked for before this pane's model fitted the view. */
  refit?: (() => void) | undefined;
}) {
  const room = useRoom();
  const spots = useSpots();
  const [size, setSize] = useState<Size>({ width: 0, height: 0 });
  const down = useRef<{ x: number; y: number } | undefined>(undefined);
  const resized = useCallback(
    (next: Size) => {
      setSize(next);
      view.onResize(next);
    },
    [view.onResize],
  );
  const session: Session | undefined = pane.session;
  return (
    <div
      data-catchlight-room-pane={pane.which ?? ""}
      data-opening={session ? undefined : ""}
      style={style}
      onPointerDownCapture={() => pane.which && room?.focusSide(pane.which)}
    >
      <Viewport.Root
        ref={canvas}
        session={session}
        camera={view.camera}
        onCameraChange={view.onCameraChange}
        onFit={(fit, bounds) => {
          view.onFit(fit, bounds);
          refit?.();
        }}
        onResize={resized}
        onError={onError}
        tabIndex={0}
        aria-label={label ? `Model canvas ${label}` : "Model canvas"}
        onPointerDown={(e: ViewportPointerEvent) => {
          if (e.event.button === 0) down.current = { x: e.event.clientX, y: e.event.clientY };
        }}
        onPointerUp={(e: ViewportPointerEvent) => {
          const from = down.current;
          down.current = undefined;
          if (!from || !session || !room) return;
          if (Math.hypot(e.event.clientX - from.x, e.event.clientY - from.y) > CLICK_SLOP) return;
          room.spotAt(session, e.world, view.camera);
        }}
      />
      {label && <span data-catchlight-pane-label="">{label}</span>}
      {!session && <span data-catchlight-pane-opening="">Opening…</span>}
      {size.width > 0 &&
        spots.map((spot, at) => {
          const [x, y] = screenAt(view.camera, size, spot);
          return <i key={at} data-catchlight-spot="" style={{ left: x, top: y }} />;
        })}
    </div>
  );
}

export function RoomStage({ canvas, onError, onCameras }: RoomStageProps) {
  const room = useRoom();
  const a = useViewportCamera();
  const b = useViewportCamera();
  const compare = room?.compare;
  const linked = compare ? compare.camera : true;
  const views: [ViewportCamera, ViewportCamera] = [a, linked ? a : b];
  const stage = useRef<HTMLDivElement>(null);
  const [wiping, setWiping] = useState(false);

  // The stage's height, at which the drawing shows at its own size.
  const setStageHeight = room?.setStageHeight;
  useEffect(() => {
    const node = stage.current;
    if (!node || !setStageHeight) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setStageHeight(entry.contentRect.height);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [setStageHeight, room !== undefined]);


  // A clip's own camera, and a place's camera asked for, move every pane.
  const clipCamera = room?.clipCamera;
  useEffect(() => {
    if (!clipCamera) return;
    a.setCamera(clipCamera);
    b.setCamera(clipCamera);
  }, [clipCamera?.center[0], clipCamera?.center[1], clipCamera?.height]);
  const ask = room?.cameraAsk;
  useEffect(() => {
    if (!ask) return;
    a.setCamera(ask.camera);
    b.setCamera(ask.camera);
  }, [ask?.n]);
  // A side that opens fits its view once; the clip's camera, or a camera
  // kept over the drawing's own size, goes back over that fit.
  const kept =
    ask?.keep && compare && (compare.a === "drawing" || compare.b === "drawing") ? ask.camera : clipCamera;
  const refit = kept
    ? () => {
        a.setCamera(kept);
        b.setCamera(kept);
      }
    : undefined;
  // Unlinking starts B where A is.
  useEffect(() => {
    if (!linked) b.setCamera(a.camera);
  }, [linked]);
  const cameras = linked ? [a.camera] : [a.camera, b.camera];
  useEffect(() => {
    onCameras?.(compare ? [views[0].camera, views[1].camera] : [a.camera]);
  }, [...cameras, compare !== undefined]);

  if (!room) return <div data-catchlight-room-stage="" data-empty="" />;
  const labels = room.show.compare?.labels ?? [];
  const labelOf = (which: Which | undefined) =>
    which ? labels.find((label) => label.which === which)?.text : undefined;
  const layout = compare?.layout;
  const wipeAt = `${((compare?.wipe ?? 0.5) * 100).toFixed(3)}%`;
  const styleOf = (which: Which | undefined): CSSProperties | undefined => {
    if (!compare || !which) return undefined;
    if (layout === "wipe")
      return { clipPath: which === "A" ? `inset(0 calc(100% - ${wipeAt}) 0 0)` : `inset(0 0 0 ${wipeAt})` };
    if (layout === "flip") return which === compare.flip ? undefined : { opacity: 0, pointerEvents: "none" };
    return undefined;
  };
  const wipeTo = (event: ReactPointerEvent<HTMLElement>) => {
    const box = stage.current?.getBoundingClientRect();
    if (box && box.width > 0) room.setWipe((event.clientX - box.left) / box.width);
  };
  return (
    <div
      ref={stage}
      data-catchlight-room-stage=""
      data-layout={layout ?? "single"}
      data-panes={room.panes.length}
    >
      {room.panes.map((pane, at) =>
        pane.drawing ? (
          <DrawingPane
            key={pane.which ?? "single"}
            pane={pane}
            view={views[at] ?? a}
            style={styleOf(pane.which)}
            label={labelOf(pane.which)}
          />
        ) : (
          <Pane
            key={pane.which ?? "single"}
            pane={pane}
            view={views[at] ?? a}
            style={styleOf(pane.which)}
            label={labelOf(pane.which)}
            canvas={at === 0 ? canvas : undefined}
            onError={onError}
            refit={refit}
          />

        ),
      )}
      {layout === "wipe" && room.show.compare?.divider && (
        <i
          data-catchlight-wipe=""
          role="separator"
          aria-orientation="vertical"
          title={room.show.compare.divider.title}
          data-dragging={wiping ? "" : undefined}
          style={{ left: wipeAt }}
          onPointerDown={(event) => {
            event.currentTarget.setPointerCapture?.(event.pointerId);
            setWiping(true);
          }}
          onPointerMove={(event) => {
            if (wiping) wipeTo(event);
          }}
          onPointerUp={(event) => {
            event.currentTarget.releasePointerCapture?.(event.pointerId);
            setWiping(false);
          }}
        />
      )}
    </div>
  );
}
