import { describe, expect, test } from "bun:test";

import { FakeReplica, ScriptedBackend } from "./fakes.js";
import type { ReviewClip } from "./protocol.gen.js";
import { Session } from "./session.js";
import { loadWasm as load, wasmBuilt as built } from "./test/wasm-module.js";
import type { WasmReplica } from "./wasm.js";

/** A replica fed one empty session of an in-tab editor. */
async function realReplica(): Promise<WasmReplica> {
  const { CatchlightEditor, Replica } = await load();
  const editor = new CatchlightEditor();
  const reply = JSON.parse(editor.handle(JSON.stringify({ id: 1, cmd: "session_create", name: "clip" })));
  const replica = new Replica();
  replica.syncFromEditor(editor, reply.body.session);
  return replica;
}

/** `wave` from 0 to 1 over ten frames of 0.1 s, with a camera rising over it. */
function review(target: string | null = "wave"): ReviewClip {
  return {
    clip: 1,
    title: "Wave",
    revision: 1,
    timestep: 0.1,
    length: 11,
    lanes: [
      {
        param: target,
        interpolation: "Linear",
        keyframes: [
          { frame: 0, value: 0 },
          { frame: 10, value: 1 },
        ],
      },
    ],
    camera: [
      { frame: 0, center: [0, 0], height: 2 },
      { frame: 10, center: [0, 1], height: 2 },
    ],
    author: { role: "human" },
  };
}

const replicas: Array<[string, boolean, () => Promise<WasmReplica>]> = [
  ["the wasm replica", built, realReplica],
  ["the fake replica", true, async () => new FakeReplica()],
];

for (const [name, available, make] of replicas) {
  describe(`a review clip held on ${name}`, () => {
    test.skipIf(!available)("is seeked, paused, played and let go, redrawing each change", async () => {
      const session = new Session(new ScriptedBackend(), 1, await make());
      let redraws = 0;
      session.onInvalidate(() => (redraws += 1));
      expect(session.clipAt()).toBeUndefined();
      expect(session.seekClip(0.5)).toBe(false);

      session.holdReviewClip(review(), undefined, 3);
      expect(session.clipAt()).toMatchObject({
        held: 3,
        frame: 0,
        playing: false,
        camera: null,
        clipCamera: false,
        length: 11,
        hasCamera: true,
        hasVoice: false,
      });
      expect(session.clipAt()!.end).toBeCloseTo(1);
      expect(session.clipAt()!.timestep).toBeCloseTo(0.1);

      expect(session.seekClip(0.52)).toBe(true);
      expect(session.clipAt()!.frame).toBe(5);
      expect(session.clipAt()!.time).toBeCloseTo(0.5);
      expect(session.setClipCamera(true)).toBe(true);
      expect(session.clipAt()!.camera!.center[1]).toBeCloseTo(0.5);
      expect(session.pauseClipOn(99)).toBe(true);
      expect(session.clipAt()!.frame).toBe(10);
      expect(session.setClipLooping([0.2, 0.4])).toBe(true);
      expect(session.playClipFrom(0.2)).toBe(true);
      expect(session.clipAt()).toMatchObject({ playing: true, frame: 2 });

      expect(session.releaseClip()).toBe(true);
      expect(session.clipAt()).toBeUndefined();
      expect(session.releaseClip()).toBe(false);
      expect(redraws).toBe(7);
      session.close();
    });

    test.skipIf(!available)("is refused with the reason it cannot be played", async () => {
      const session = new Session(new ScriptedBackend(), 1, await make());
      expect(() => session.holdReviewClip(review(null), undefined, 1)).toThrow(
        /^“Wave” cannot be played: /,
      );
      expect(() => session.holdAnimation("nope", 1)).toThrow(
        "The animation “nope” could not be played.",
      );
      expect(session.clipAt()).toBeUndefined();
      session.close();
    });
  });
}
