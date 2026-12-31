/** Face and pose tracking mapped onto the bundled Lan rig; drives the player. */
import type { Camera, Player } from "@catchlight/player";
import { PlayerCanvas } from "./player-canvas.js";
import type { FaceLandmarker, PoseLandmarker, PoseLandmarkerResult } from "@mediapipe/tasks-vision";
import { useEffect, useRef, useState } from "react";
import { StatsForNerds, TierBadge, trackingStats } from "./face-stats.js";

const FACE_CAMERA: Camera = { center: [-3, 770], height: 520 };

const MODELS = "https://storage.googleapis.com/mediapipe-models";
/** MediaPipe pose landmark indices; "left" is the subject's own left. */
const LEFT_SHOULDER = 11, RIGHT_SHOULDER = 12, LEFT_HIP = 23, RIGHT_HIP = 24;
/** Share of the gap to the target closed per detection. */
const BODY_EASE = 0.35;

/** One Euro filter settings: the cutoff in Hz at rest, and how fast it rises
 * with speed in rig units per second. Head params are in degrees. */
const STEADY = { head: { minCutoff: 1, beta: 0.02 }, face: { minCutoff: 1.5, beta: 1 } };

function oneEuro({ minCutoff, beta }: { minCutoff: number; beta: number }) {
  let last: { t: number; x: number; dx: number } | undefined;
  const alpha = (cutoff: number, dt: number) => 1 / (1 + 1 / (2 * Math.PI * cutoff * dt));
  return (x: number, ms: number) => {
    const dt = last ? (ms - last.t) / 1000 : 0;
    if (!last || dt <= 0) { last = { t: ms, x, dx: 0 }; return x; }
    const dx = last.dx + alpha(1, dt) * ((x - last.x) / dt - last.dx);
    const smoothed = last.x + alpha(minCutoff + beta * Math.abs(dx), dt) * (x - last.x);
    last = { t: ms, x: smoothed, dx };
    return smoothed;
  };
}

/** Torso targets in rig units, unmirrored and before clamping. A param is
 * absent while the landmarks it needs are out of view. */
export function torsoTargets(result: PoseLandmarkerResult): Map<string, number> {
  const targets = new Map<string, number>();
  const image = result.landmarks[0], world = result.worldLandmarks[0];
  if (!image || !world) return targets;
  const seen = (...indices: number[]) => indices.every(i => (image[i]?.visibility ?? 0) > 0.5);
  if (!seen(LEFT_SHOULDER, RIGHT_SHOULDER)) return targets;
  const degrees = 180 / Math.PI;
  // World landmarks are metric: x toward image right, y down, z away from the camera.
  const l = world[LEFT_SHOULDER]!, r = world[RIGHT_SHOULDER]!;
  // The rig's torso range is a few degrees, so a real turn is scaled down to fit.
  targets.set("body_yaw", Math.atan2(r.z - l.z, l.x - r.x) * degrees * 0.5);
  // Lan's roll params are positive tilting toward her right.
  targets.set("body_roll", Math.atan2(l.y - r.y, l.x - r.x) * degrees);
  // Sway: the shoulder midpoint reaches the full range a quarter frame off centre.
  targets.set("body_move_x", (0.5 - (image[LEFT_SHOULDER]!.x + image[RIGHT_SHOULDER]!.x) / 2) * 40);
  if (seen(LEFT_HIP, RIGHT_HIP)) {
    const lh = world[LEFT_HIP]!, rh = world[RIGHT_HIP]!;
    // Lan's body_pitch is positive leaning toward the viewer.
    const up = (lh.y + rh.y - l.y - r.y) / 2, forward = (lh.z + rh.z - l.z - r.z) / 2;
    targets.set("body_pitch", Math.atan2(forward, up) * degrees * 0.5);
  }
  return targets;
}

export function FaceDemo({ player, canvas }: { player: Player; canvas: HTMLCanvasElement }) {
  const tier = player.gpuTier;
  const video = useRef<HTMLVideoElement>(null);
  const [stats] = useState(trackingStats);
  const [mirrored, setMirrored] = useState(true);
  const mirror = useRef(mirrored);
  mirror.current = mirrored;
  const [nerdy, setNerdy] = useState(false);
  const [active, setActive] = useState(false);
  const [status, setStatus] = useState("Ready when you are. Place your face in view of the camera.");
  const [error, setError] = useState("");

  useEffect(() => {
    if (!active) return;
    let disposed = false;
    let stream: MediaStream | undefined;
    let detector: FaceLandmarker | undefined;
    let poser: PoseLandmarker | undefined;
    const body = new Map<string, number>();
    const filters = new Map<string, (x: number, ms: number) => number>();
    let frame = 0;
    const params = player.params();
    const pose = (name: string, value: number) => {
      const param = params.find(p => p.name === name || p.id === name);
      if (!param) return;
      player.setParam(param.id, Math.max(param.min, Math.min(param.max, value)));
      stats.driven.set(param.name, value);
    };
    const reset = () => {
      for (const p of params) player.setParam(p.id, p.default);
      stats.driven.clear();
      stats.shapes = [];
      body.clear();
      filters.clear();
    };
    const cleanup = () => {
      disposed = true;
      cancelAnimationFrame(frame);
      stream?.getTracks().forEach(track => track.stop());
      detector?.close();
      detector = undefined;
      poser?.close();
      poser = undefined;
      if (video.current) video.current.srcObject = null;
      reset();
    };
    const fail = (cause: unknown) => {
      cleanup();
      setActive(false);
      setError(cause instanceof Error ? cause.message : String(cause));
      setStatus("Tracking stopped. Check camera permissions and your connection, then try again.");
    };
    async function start() {
      setError("");
      setStatus("Waiting for camera permission…");
      if (!navigator.mediaDevices?.getUserMedia) throw new Error("Camera access requires HTTPS and a supported browser.");
      const acquired = await navigator.mediaDevices.getUserMedia({ video: { facingMode: "user", width: 640, height: 480 }, audio: false });
      if (disposed) { acquired.getTracks().forEach(track => track.stop()); return; }
      stream = acquired;
      stream.getVideoTracks()[0]?.addEventListener("ended", () => { if (!disposed) fail(new Error("The camera disconnected.")); });
      const element = video.current!;
      element.srcObject = stream;
      await element.play();
      if (disposed) return;
      setStatus("Loading face tracking…");
      const { FaceLandmarker, FilesetResolver, PoseLandmarker } = await import("@mediapipe/tasks-vision");
      const files = await FilesetResolver.forVisionTasks("https://cdn.jsdelivr.net/npm/@mediapipe/tasks-vision@1.5.0/wasm");
      if (disposed) return;
      const [loaded, torso] = await Promise.all([
        FaceLandmarker.createFromOptions(files, {
          baseOptions: { modelAssetPath: `${MODELS}/face_landmarker/face_landmarker/float16/1/face_landmarker.task` },
          runningMode: "VIDEO", numFaces: 1, outputFaceBlendshapes: true,
          outputFacialTransformationMatrixes: true,
        }).then(value => {
          if (disposed) value.close();
          else detector = value;
          return value;
        }),
        PoseLandmarker.createFromOptions(files, {
          baseOptions: { modelAssetPath: `${MODELS}/pose_landmarker/pose_landmarker_lite/float16/1/pose_landmarker_lite.task` },
          runningMode: "VIDEO", numPoses: 1,
        }).then(value => {
          if (disposed) value.close();
          else poser = value;
          return value;
        }),
      ]);
      if (disposed) return;
      let lastTime = -1;
      let lastFrame = 0;
      const tick = (now: number) => {
        if (disposed) return;
        try {
          // Limit synchronous inference to 30 fps and never process a frame twice.
          if (element.readyState >= 2 && element.currentTime !== lastTime && now - lastFrame >= 33) {
            lastTime = element.currentTime;
            lastFrame = now;
            const started = performance.now();
            const result = loaded.detectForVideo(element, now);
            const posture = torso.detectForVideo(element, now);
            stats.inferenceMs = performance.now() - started;
            stats.detections++;
            if (result.faceLandmarks.length === 0) {
              reset();
              setStatus("No face in view. Face the camera in good light.");
            } else {
              setStatus("Tracking live — turn your head, blink, raise your brows, open your mouth, or lean.");
              stats.faces++;
              const categories = result.faceBlendshapes[0]?.categories ?? [];
              stats.shapes = categories.filter(c => c.categoryName !== "_neutral")
                .sort((a, b) => b.score - a.score).slice(0, 6).map(c => [c.categoryName, c.score]);
              const scores = new Map(categories.map(c => [c.categoryName, c.score]));
              const score = (name: string) => scores.get(name) ?? 0;
              // Mirrored, Lan moves like your reflection: your left eye drives
              // the eye on the same side of the screen, and turns follow suit.
              const flip = mirror.current;
              const side = flip ? -1 : 1;
              // Blinks stay unfiltered: any lag makes them look sluggish.
              const steady = (name: string, value: number, kind: keyof typeof STEADY) => {
                let filter = filters.get(name);
                if (!filter) filters.set(name, filter = oneEuro(STEADY[kind]));
                pose(name, filter(value, now));
              };
              pose(flip ? "eye_right_open" : "eye_left_open", 1 - score("eyeBlinkLeft"));
              pose(flip ? "eye_left_open" : "eye_right_open", 1 - score("eyeBlinkRight"));
              steady("mouth_open", score("jawOpen") * 1.5, "face");
              steady("mouth_smile", (score("mouthSmileLeft") + score("mouthSmileRight")) / 2, "face");
              // Brow scores rarely pass 0.6, so they are scaled toward the rig's full range.
              for (const [subject, own] of [["Left", flip ? "right" : "left"], ["Right", flip ? "left" : "right"]] as const) {
                const down = score(`browDown${subject}`);
                steady(`brow_${own}_height`, (score(`browOuterUp${subject}`) - down) * 1.5, "face");
                steady(`brow_${own}_inner_height`, (score("browInnerUp") - down) * 1.5, "face");
                // Speech moves the mouth's corners a little, and only a smile past that reaches the eyes.
                steady(`eye_${own}_smile`, Math.max(0, (score(`mouthSmile${subject}`) - 0.3) / 0.5), "face");
              }
              // MediaPipe's rotation matrix is column-major.
              const m = result.facialTransformationMatrixes[0]?.data;
              if (m) {
                const degrees = 180 / Math.PI;
                steady("head_yaw", side * Math.atan2(m[8]!, m[10]!) * degrees, "head");
                steady("head_pitch", -Math.atan2(-m[9]!, Math.hypot(m[8]!, m[10]!)) * degrees, "head");
                steady("head_roll", side * Math.atan2(m[1]!, m[5]!) * degrees, "head");
              }
              const targets = torsoTargets(posture);
              for (const name of ["body_yaw", "body_roll", "body_move_x", "body_pitch"]) {
                // Like the head, turns and sway flip with the mirror; a lean does not.
                const target = (targets.get(name) ?? 0) * (name === "body_pitch" ? 1 : -side);
                const eased = (body.get(name) ?? 0) + (target - (body.get(name) ?? 0)) * BODY_EASE;
                body.set(name, eased);
                pose(name, eased);
              }
            }
          }
          frame = requestAnimationFrame(tick);
        } catch (cause) { fail(cause); }
      };
      frame = requestAnimationFrame(tick);
    }
    void start().catch(cause => { if (!disposed) fail(cause); });
    // Page navigation and backgrounding must release the camera as well as unmount.
    const stop = () => { cleanup(); setActive(false); setStatus("Camera stopped."); };
    const hidden = () => { if (document.hidden) stop(); };
    window.addEventListener("pagehide", stop);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      window.removeEventListener("pagehide", stop);
      document.removeEventListener("visibilitychange", hidden);
      cleanup();
    };
  }, [active, player, stats]);

  return <main className="face-demo">
    <div className="face-stage">
      <PlayerCanvas player={player} canvas={canvas} camera={FACE_CAMERA} label="The character following your face" />
      <TierBadge tier={tier} />
      {nerdy && <StatsForNerds player={player} stats={stats} video={video.current} canvas={canvas}
        tier={tier} mirrored={mirrored} active={active} onClose={() => setNerdy(false)} />}
    </div>
    <aside className="face-controls">
      <p className="eyebrow">LIVE PERFORMANCE</p><h1>Your expressions.<br />Her animation.</h1>
      <p>Turn your head, blink, raise your brows, open your mouth, and lean or turn your shoulders to bring the character to life.</p>
      <video ref={video} muted playsInline className={mirrored ? "mirrored" : undefined}
        aria-label={mirrored ? "Mirrored camera preview" : "Camera preview"} />
      <p role="status">{status}</p>
      {error && <p role="alert" className="camera-error">{error}</p>}
      <button type="button" onClick={() => { setActive(!active); if (active) setStatus("Camera stopped."); }}>{active ? "Stop camera" : "Start camera"}</button>
      <div className="face-toggles">
        <label><input type="checkbox" role="switch" checked={mirrored} onChange={e => setMirrored(e.target.checked)} />Mirror left and right</label>
        <label><input type="checkbox" role="switch" checked={nerdy} onChange={e => setNerdy(e.target.checked)} />Stats for nerds</label>
      </div>
      <p className="privacy-note">Camera frames stay in your browser. Tracking assets download from Google and jsDelivr when you start. No audio is captured.</p>
    </aside>
  </main>;
}
