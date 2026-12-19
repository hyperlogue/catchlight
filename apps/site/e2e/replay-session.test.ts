import { expect, test } from "bun:test";
import { existsSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { InTabBackend, MemoryProjectLibrary, MemoryStorage } from "@catchlight/editor-core";
import type { Command, ResponseBody } from "@catchlight/editor-core";

import { loadWasm, wasmBuilt } from "../../../packages/editor-core/src/test/wasm-module.ts";
import { beats, caption, Replayer } from "../src/replay.ts";
import type { Names, Recording } from "../src/replay.ts";
import session from "../src/replay/session.json";

const recording = session as Recording;
const model = fileURLToPath(new URL("../../../assets/characters/lan.clm", import.meta.url));
// A Git LFS pointer until the objects are fetched.
const modelFetched = existsSync(model) && statSync(model).size > 4096;
const NAMES: Names = { clip: (clip) => `clip ${clip}`, part: (node) => node };

test("the session reads as the loop: brief, round 1, comments, round 2, acceptance", () => {
  const kinds = beats(recording).map((beat) => beat.kind);
  const story = ["brief", "save", "clips", "check", "present", "question", "pick", "comment", "send", "read", "edit", "save", "replays", "answer", "accept"];
  let at = 0;
  for (const kind of story) {
    const found = kinds.indexOf(kind as never, at);
    expect(found).toBeGreaterThanOrEqual(at);
    at = found + 1;
  }
  const said = beats(recording).map((beat) => caption(beat, NAMES));
  expect(said[0]).toStartWith("You brief the agent");
  expect(said.at(-1)).toMatch(/^You accept v\d+\./);
  for (const line of said) expect(line).not.toMatch(/undefined|\[object/);
});

test("recorded Ids are mapped onto the ones this host hands out", async () => {
  const sent: Command[] = [];
  let thread = 40;
  const replayer = new Replayer(async (command) => {
    sent.push(command);
    if (command.cmd === "review_thread_add") return { result: "thread", thread: { thread: ++thread, comments: [{ comment: 90 }] } } as unknown as ResponseBody;
    return { result: "empty" } as ResponseBody;
  });
  await replayer.apply(
    { who: "person", at: 0, command: { cmd: "review_thread_add", body: "x" }, ids: { thread: { thread: 2, comments: [{ comment: 4 }] } } },
    7,
  );
  await replayer.apply({ who: "agent", at: 1, command: { cmd: "review_comment_add", thread: 2, version: 5, place: { compare: 1 } } }, 7);
  expect(sent[1]).toMatchObject({ cmd: "review_comment_add", session: 7, thread: 41, version: 5, place: { compare: 1 } });
  expect(replayer.id("comment", 4)).toBe(90);
});

test.skipIf(!wasmBuilt || !modelFetched)("the whole session replays on the editor in a tab", async () => {
  const { CatchlightEditor } = await loadWasm();
  const tab = new InTabBackend(new CatchlightEditor(), new MemoryStorage(), { projects: new MemoryProjectLibrary() });
  try {
    const bytes = new Uint8Array(await Bun.file(model).arrayBuffer());
    const opened = await tab.sendWith({ cmd: "session_create", name: "Sample", source: { format: "clm" } }, [["model", bytes]]);
    const session = (opened.body as { session: number }).session;
    // A comment of the visitor's own between beats shifts every Id after it.
    let visited = false;
    const replayer = new Replayer(async (command) => (await tab.sendWith(command, [])).body);
    for (const beat of beats(recording)) {
      for (const event of beat.events) await replayer.apply(event, session);
      if (beat.kind === "comment" && !visited) {
        visited = true;
        await tab.send({
          cmd: "review_thread_add",
          session,
          target: { kind: "model" },
          author: { role: "human" },
          body: "A visitor's own comment",
          pose: [],
          images: [],
        });
      }
    }
    const versions = await tab.send({ cmd: "version_list", session });
    if (versions.body.result !== "versions") throw new Error("not a version list");
    expect(versions.body.versions.map((v) => v.label)).toEqual(["Round 1", "Hair A", "Hair B", "Round 2", "Round 2"]);
    expect(versions.body.accepted).toBe(5);
    const review = await tab.send({ cmd: "review_get", session });
    if (review.body.result !== "review") throw new Error("not a review");
    const said = review.body.review.threads.flatMap((t) => t.comments.map((c) => c.body));
    expect(said).toContain("Pick v3");
    expect(said.filter((body) => body === "A visitor's own comment")).toHaveLength(1);
    // Every answer points at round 2 beside round 1.
    const answers = review.body.review.threads.flatMap((t) => t.comments).filter((c) => c.place?.compare === 1);
    expect(answers.map((c) => c.version)).toEqual([5, 5, 5]);
  } finally {
    tab.close();
  }
}, 120_000);
