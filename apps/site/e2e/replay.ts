/**
 * The editor demo's replay of a recorded authoring session: it steps to the
 * last beat with the captions in their recorded order, a review clip plays
 * on the character, and a visitor who takes over at a pause comments without
 * breaking the rest of the replay.
 */

import assert from "node:assert/strict";
import type { Page } from "playwright-core";

interface ReplayProbe {
  replay: {
    beats: Array<{ who: string; kind: string }>;
    state: { applied: number; busy: boolean; problem: string | undefined };
  };
}

const probe = (page: Page) =>
  page.evaluate(() => {
    const { replay } = (globalThis as unknown as { __catchlightProbe: ReplayProbe }).__catchlightProbe;
    return { kinds: replay.beats.map((beat) => beat.kind), ...replay.state };
  });

/** The beats a visitor must see, in this order, for the loop to read. */
const STORY = ["brief", "save", "clips", "present", "question", "pick", "comment", "send", "read", "edit", "save", "replays", "answer", "accept"];

export async function replayDemo(page: Page, site: string, shot: (name: string) => Promise<void>): Promise<void> {
  await page.goto(`${site}?demo=editor&probe=1`);
  await page.locator("[data-replay]").waitFor({ timeout: 60000 });
  await page.locator("[data-catchlight-room]").waitFor();
  const { kinds } = await probe(page);
  let at = 0;
  for (const kind of STORY) {
    const found = kinds.indexOf(kind, at);
    assert.ok(found >= 0, `the session has no ${kind} beat after beat ${at}: ${kinds.join(", ")}`);
    at = found + 1;
  }

  const captions: string[] = [];
  const next = async () => {
    const before = (await probe(page)).applied;
    await page.locator("[data-replay-next]").click();
    await page.waitForFunction(
      (want) => {
        const { replay } = (globalThis as unknown as { __catchlightProbe: ReplayProbe }).__catchlightProbe;
        return (replay.state.applied === want && !replay.state.busy) || replay.state.problem !== undefined;
      },
      before + 1,
      { timeout: 60000 },
    );
    const state = await probe(page);
    assert.equal(state.problem, undefined, `beat ${before + 1} failed: ${state.problem}`);
    captions.push((await page.locator("[data-replay-caption]").textContent()) ?? "");
  };

  const until = async (kind: string) => {
    for (;;) {
      await next();
      if (kinds[(await probe(page)).applied - 1] === kind) return;
    }
  };

  await until("present");
  await page.locator("[data-catchlight-round-card]").waitFor();
  await page.locator("[data-catchlight-transport][data-playing]").waitFor({ timeout: 15000 });
  const time = page.locator("[data-catchlight-time]");
  const first = await time.textContent();
  await page.waitForTimeout(800);
  assert.notEqual(await time.textContent(), first, "the round's clip does not play");
  await shot("1-round-1");

  await until("comment");
  await page.locator("[data-catchlight-marker]").first().waitFor();
  await shot("2-comment");

  // Take over at a pause: the visitor writes a comment of their own.
  await page.locator("[data-catchlight-comment-here]").click();
  const composer = page.getByPlaceholder("What should change?");
  await composer.fill("A comment of my own, kept in this tab.");
  await composer.press("Control+Enter");
  await page.getByText("A comment of my own, kept in this tab.").first().waitFor();
  assert.match((await page.locator("[data-replay-hint]").textContent()) ?? "", /stays in this tab/);

  await until("answer");
  await page.locator("[data-catchlight-compare-bar]").waitFor({ timeout: 15000 });
  await shot("3-compare");

  while ((await probe(page)).applied < kinds.length) await next();
  await page.locator("[data-catchlight-round-chip][data-accepted], [data-catchlight-round-chip] [data-accepted]").first().waitFor({ timeout: 5000 }).catch(() => undefined);
  await shot("4-accepted");

  const said = captions.map((caption) => caption.trim());
  assert.match(said[0]!, /^You brief the agent/);
  assert.match(said.at(-1)!, /^You accept v\d+/);
  const order = [/^The agent presents v1/, /^The agent asks/, /^You comment/, /^You press Send/, /^The agent answers/, /^You accept/];
  let from = 0;
  for (const pattern of order) {
    const index = said.findIndex((caption, i) => i >= from && pattern.test(caption));
    assert.ok(index >= 0, `no caption matching ${pattern} after ${from}: ${said.join(" | ")}`);
    from = index + 1;
  }
  console.log(`     replay: ${said.length} beats, last: ${said.at(-1)}`);
}
