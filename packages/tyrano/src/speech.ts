import { startLipSync, type LipSync, type Voice } from "@catchlight/player";
import pinyin from "tiny-pinyin";
import type { MeshPlayer } from "@catchlight/wasm/mesh.js";

export interface Dialogue {
  stat: {
    is_adding_text: boolean;
    is_click_text: boolean;
    is_skip: boolean;
    map_vo: { vochara: Record<string, { buf: string }> };
  };
  tmp: { map_se: Record<string, {
    playing(): boolean;
    _sounds: { _node: AudioNode | HTMLMediaElement; _paused: boolean }[];
  }> };
  getMessageCurrentSpan(): { 0?: HTMLElement };
  on(event: string, fn: () => void): void;
}

// TyranoScript 6.03b appends one span per text tag, then reveals its .char
// children in sequence. Read only the new letters, including at custom speeds.
export function revealedText(kag: Dialogue) {
  let letters: HTMLElement[] = [];
  let next = 0, line = 0, kana = false;
  kag.on("tag-text-message", () => {
    queueMicrotask(() => {
      const span = kag.getMessageCurrentSpan()[0]?.lastElementChild;
      letters = Array.from(span?.querySelectorAll<HTMLElement>(".char") ?? []);
      kana = /[ぁ-ゖァ-ヶ]/u.test(span?.textContent ?? "");
      next = 0;
      line++;
    });
  });
  kag.on("load-start", () => { letters = []; line++; });
  const visible = (el: HTMLElement) => el.style.visibility === "visible" || el.classList.contains("animchar");
  function current() {
    if (!kag.stat.is_adding_text || kag.stat.is_skip || kag.stat.is_click_text) return;
    while (next < letters.length) {
      const letter = letters[next]!;
      const entity = letter.querySelector<HTMLElement>(".entity");
      if (!visible(letter) && !(entity && visible(entity))) break;
      next++;
    }
    const letter = letters[next - 1]?.textContent?.toLowerCase();
    // Do not infer a Mandarin reading for kanji in mixed Japanese text.
    return kana && letter && /\p{Script=Han}/u.test(letter) ? "d" : letter;
  }
  return { current, get line() { return line; } };
}

export type TextReveal = ReturnType<typeof revealedText>;
type Held = (kind: string, name: string) => number | undefined;

// Approximate a Mandarin syllable by its vowel nucleus. Keep closed lips
// briefly for bilabial initials if the reveal speed allows two poses.
function mandarin(letter: string) {
  const syllable = pinyin.convertToPinyin(letter, "", true);
  const vowel = syllable.includes("ong") ? "o"
    : syllable.match(/[aoe]/)?.[0] ?? syllable.match(/[iuv]$/)?.[0] ?? syllable.match(/[iuv]/)?.[0];
  return { closed: /^[bpm]/.test(syllable), vowel: vowel === "v" ? "u" : vowel ?? "d" };
}

function shape(letter?: string): [viseme: string, weight: number, jaw: number] {
  if (letter && /[ぁ-ゖァ-ヶ]/u.test(letter)) {
    const kana = letter >= "ァ" ? String.fromCharCode(letter.charCodeAt(0) - 0x60) : letter;
    if ("あぁかがさざただなはばぱまやゃらわゎ".includes(kana)) letter = "a";
    else if ("いぃきぎしじちぢにひびぴみりゐ".includes(kana)) letter = "i";
    else if ("うぅくぐすずつづぬふぶぷむゆゅるゔ".includes(kana)) letter = "u";
    else if ("えぇけげせぜてでねへべぺめれゑ".includes(kana)) letter = "e";
    else if ("おぉこごそぞとどのほぼぽもよょろを".includes(kana)) letter = "o";
    else if ("んっ".includes(kana)) letter = "m";
  }
  switch (letter) {
    case "a": return ["ae", 0.56, 0.44];
    case "e": return ["eh", 0.66, 0.3];
    case "i": case "y": return ["iy", 0.68, 0.16];
    case "o": return ["ow", 0.62, 0.38];
    case "u": case "w": return ["uw", 0.72, 0.24];
    case "m": case "b": case "p": return ["pp", 1, 0];
    case "s": case "z": return ["ss", 0.65, 0.12];
    case "f": case "v": return ["ff", 0.65, 0.09];
    case "r": return ["rr", 0.55, 0.18];
    default: return letter && /[\p{L}\p{N}]/u.test(letter) ? ["dd", 0.58, 0.12] : ["", 0, 0];
  }
}

export function textMouth(player: Pick<MeshPlayer, "visemes" | "viseme" | "control">, held: Held) {
  const available = new Set(player.visemes());
  const weights = new Map<string, number>();
  let jaw = 0;
  let previous: string | undefined;
  let syllable: ReturnType<typeof mandarin> | undefined;
  let elapsed = 0;
  return (letter: string | undefined, dt: number) => {
    if (previous !== letter) {
      previous = letter;
      syllable = letter && /\p{Script=Han}/u.test(letter) && pinyin.isSupported() ? mandarin(letter) : undefined;
      elapsed = 0;
    }
    if (!letter && !jaw && !weights.size) return;
    elapsed += dt;
    const sound = syllable ? (syllable.closed && elapsed < 0.03 ? "m" : syllable.vowel) : letter;
    const [name, weight, opening] = shape(sound);
    const blend = 1 - Math.exp(-dt / (name === "pp" ? 0.02 : 0.045));
    if (available.has(name) && !weights.has(name)) weights.set(name, 0);
    for (const [key, current] of weights) {
      const next = current + ((key === name ? weight : 0) - current) * blend;
      if (next < 0.005) weights.delete(key);
      else weights.set(key, next);
      player.viseme(key, weights.get(key) ?? held("viseme", key));
    }
    const goal = available.has(name) ? 0 : opening;
    if (jaw || goal) {
      jaw += (goal - jaw) * blend;
      if (jaw < 0.005) jaw = 0;
      player.control("mouth_open", jaw || held("control", "mouth_open"));
    }
  };
}

export function speech(player: MeshPlayer, kag: Dialogue, text: TextReveal, held: Held) {
  const pose = textMouth(player, held);
  const supported = player.visemes();
  const canSync = player.lipSyncVisemes().some(name => supported.includes(name));
  let voicedLine: number | undefined;
  let source: AudioNode | undefined;
  let sync: LipSync | undefined;
  let disposed = false;
  const target = {
    get closed() { return disposed; },
    pushVoice: player.pushVoice.bind(player),
    voiceLatency: player.voiceLatency.bind(player),
    voice(): Voice | undefined {
      const data = player.voice();
      return data ? JSON.parse(data) : undefined;
    },
    clearVoice() { if (!disposed) player.clearVoice(); },
  };
  function listen(node?: AudioNode) {
    if (node === source) return;
    sync?.stop();
    sync = undefined;
    source = node;
    if (!node) return;
    void startLipSync(target, node).then(tap => {
      if (source === node && !disposed) sync = tap;
      else tap.stop();
    }, error => console.warn("[Catchlight] Cannot follow voice", error));
  }
  return {
    step(dt: number, talking: boolean, buf?: string) {
      const enabled = talking && !kag.stat.is_skip;
      const sound = enabled && canSync && buf ? kag.tmp.map_se[buf] : undefined;
      // As in Tyrano's analyzeAudioForLipSync, tap the individual Howler
      // sound. The host retains its output, volume and playback controls.
      const node = sound?.playing() ? sound._sounds.find(s => !s._paused)?._node : undefined;
      listen(typeof AudioNode !== "undefined" && node instanceof AudioNode ? node : undefined);
      // A paused or finished voice must stay silent even if the text is slower.
      if (source) voicedLine = text.line;
      pose(enabled && voicedLine !== text.line ? text.current() : undefined, dt);
    },
    dispose() {
      disposed = true;
      listen();
    },
  };
}
