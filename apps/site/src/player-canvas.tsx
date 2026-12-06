import { panTo, wheelNotches, zoomAbout, ZOOM_PER_NOTCH } from "@catchlight/player";
import type { Camera, Player, Point } from "@catchlight/player";
import { useLayoutEffect, useRef } from "react";

export function PlayerCanvas({ player, canvas, camera, label }: {
  player: Player;
  canvas: HTMLCanvasElement;
  camera: Camera;
  label: string;
}) {
  const host = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    host.current!.append(canvas);
    canvas.setAttribute("aria-label", label);
    canvas.dataset.catchlightViewport = "";
    let current = camera;
    player.setCamera(current);
    const controller = new AbortController();
    const { signal } = controller;
    const at = (event: MouseEvent): Point => {
      const box = canvas.getBoundingClientRect();
      return [event.clientX - box.left, event.clientY - box.top];
    };
    canvas.addEventListener("wheel", event => {
      event.preventDefault();
      current = zoomAbout(current, canvas.getBoundingClientRect(), at(event),
        ZOOM_PER_NOTCH ** wheelNotches(event.deltaY, event.deltaMode));
      player.setCamera(current);
    }, { signal, passive: false });

    let space = false;
    let pan: { id: number; start: Point; camera: Camera } | undefined;
    window.addEventListener("keydown", event => {
      if (event.code !== "Space" || (event.target instanceof HTMLElement &&
        (event.target.isContentEditable || event.target.matches("input,textarea,select,button,summary")))) return;
      space = true;
      event.preventDefault();
    }, { signal });
    window.addEventListener("keyup", event => { if (event.code === "Space") space = false; }, { signal });
    window.addEventListener("blur", () => { space = false; pan = undefined; }, { signal });
    canvas.addEventListener("pointerdown", event => {
      if (event.button !== 1 && !(space && event.button === 0)) return;
      event.preventDefault();
      pan = { id: event.pointerId, start: at(event), camera: current };
      canvas.setPointerCapture(event.pointerId);
    }, { signal });
    canvas.addEventListener("pointermove", event => {
      if (pan?.id !== event.pointerId) return;
      current = panTo(pan.camera, pan.start, canvas.getBoundingClientRect(), at(event));
      player.setCamera(current);
    }, { signal });
    canvas.addEventListener("lostpointercapture", event => {
      if (pan?.id === event.pointerId) pan = undefined;
    }, { signal });
    return () => { controller.abort(); canvas.remove(); };
  }, [player, canvas, camera, label]);
  return <div ref={host} className="player-canvas" />;
}
