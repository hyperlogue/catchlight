import { expect, test } from "bun:test";
import { textMouth } from "../src/speech";

function mouth(visemes: string[], held?: [string, number]) {
  const live = new Map<string, number>();
  const set = (name: string, value?: number | null) => {
    if (value === undefined || value === null) live.delete(name);
    else live.set(name, value);
  };
  const step = textMouth({ visemes: () => visemes, viseme: set, control: set },
    (_, name) => held?.[0] === name ? held[1] : undefined);
  return { step, live };
}

test("unvoiced vowels crossfade, close on m, and release the mouth during the wait", () => {
  const { step, live } = mouth(["ae", "uw", "pp"]);
  step("a", 0.09);
  const a = live.get("ae")!;
  expect(a).toBeGreaterThan(0.4);
  step("u", 0.02);
  expect(live.get("ae")).toBeLessThan(a);
  expect(live.get("uw")).toBeGreaterThan(0);
  expect(live.size).toBe(2);
  step("m", 0.1);
  expect(live.get("pp")).toBeGreaterThan(0.95);
  for (let i = 0; i < 20; i++) step(undefined, 1 / 60);
  expect(live.size).toBe(0);
});

test("punctuation releases the speech shape back to the authored pose", () => {
  const { step, live } = mouth(["eh"], ["eh", 0.1]);
  step("e", 0.1);
  expect(live.get("eh")).toBeGreaterThan(0.1);
  for (let i = 0; i < 3; i++) step("。", 0.1);
  expect(live.get("eh")).toBe(0.1);
});

test("hiragana and katakana share vowel shapes on silent lines", () => {
  const { step, live } = mouth(["ae", "uw", "pp"]);
  step("ラ", 0.1);
  expect(live.get("ae")).toBeGreaterThan(0);
  step("く", 0.1);
  expect(live.get("uw")).toBeGreaterThan(0);
  step("ん", 0.1);
  expect(live.get("pp")).toBeGreaterThan(0.95);
});

test("a character without visemes uses its jaw and stops on a skipped line", () => {
  const { step, live } = mouth([]);
  step("a", 0.1);
  expect(live.get("mouth_open")).toBeGreaterThan(0.3);
  for (let i = 0; i < 3; i++) step(undefined, 0.1);
  expect(live.size).toBe(0);
});

test("silent Mandarin moves from closed initials to different vowels", () => {
  const { step, live } = mouth(["pp", "ae", "iy", "ow", "uw", "dd"]);
  step("妈", 0.016);
  expect(live.get("pp")).toBeGreaterThan(0.4);
  step("妈", 0.08);
  expect(live.get("ae")).toBeGreaterThan(0.4);
  step("你", 0.1);
  expect(live.get("iy")).toBeGreaterThan(0.5);
  step("我", 0.1);
  expect(live.get("ow")).toBeGreaterThan(0.5);
  step("鱼", 0.1);
  expect(live.get("uw")).toBeGreaterThan(0.5);
  expect(live.has("dd")).toBeFalse();
});
