import lanUrl from "../../../assets/characters/lan.clm?url";
import lanHeroUrl from "../../../assets/characters/lan-hero.clm?url";
import { downloadModel, showProcessing } from "./loading.js";

/** A bundled asset URL or development route. */
export type Example = { file: string; name: string; size?: number };
declare const __CATCHLIGHT_LAN_SIZE__: number;
declare const __CATCHLIGHT_LAN_HERO_SIZE__: number;
export const lan: Example = { file: lanUrl, name: "Lan.clm", size: __CATCHLIGHT_LAN_SIZE__ };
/** Lan from the waist up, for the homepage's hero: `scripts/hero-model.py` makes her from `lan`. */
export const lanHero: Example = { file: lanHeroUrl, name: "Lan.clm", size: __CATCHLIGHT_LAN_HERO_SIZE__ };

export async function loadExample(example: Example): Promise<Uint8Array> {
  const url = new URL(example.file, new URL(import.meta.env.BASE_URL, location.href)).href;
  const bytes = await downloadModel(url, example.name, example.size);
  await showProcessing(example.name);
  return bytes;
}
