import * as z from "zod";
import { latin } from "./latin";

export const lyricsSchema = z.object({
  id: z.number().int().positive().optional(), instrumental: z.boolean(),
  source: z.enum(["LRCLIB", "Lyrics.ovh"]).default("LRCLIB"),
  plainLyrics: z.string().max(100_000).nullable(), syncedLyrics: z.string().max(100_000).nullable(),
});
export type Lyrics = z.infer<typeof lyricsSchema>;

const attributionSchema = z.object({
  source: z.string().trim().min(1).max(200),
  copyright: z.string().trim().min(1).max(500).optional().catch(undefined),
  trackingUrl: z.url({ protocol: /^https$/, hostname: /(^|\.)musixmatch\.com$/ }).max(2048).optional().catch(undefined),
});
export type LyricsAttribution = z.infer<typeof attributionSchema>;
/** Provider attribution from a lyrics response; null when absent or malformed. */
export function lyricsAttribution(body: unknown): LyricsAttribution | null {
  const parsed = attributionSchema.safeParse(body);
  return parsed.success ? parsed.data : null;
}
export interface LyricWord { time: number; text: string }
export interface LyricLine { time: number; text: string; words?: LyricWord[] }

const milliseconds = (minutes: string, seconds: string, fraction = "") =>
  (Number(minutes) * 60 + Number(seconds)) * 1000 + Number(fraction.padEnd(3, "0"));

export function parseLrc(source: string): LyricLine[] {
  const lines: LyricLine[] = [];
  const offset = Number(/\[offset:([+-]?\d+)\]/i.exec(source)?.[1] ?? 0);
  for (const line of source.split(/\r?\n/)) {
    const content = line.replace(/\[\d{1,3}:\d{2}(?:\.\d{1,3})?\]/g, "").trim();
    const text = content.replace(/<\d{1,3}:\d{2}(?:\.\d{1,3})?>/g, "").trim();
    const words: LyricWord[] = [];
    for (const match of content.matchAll(/<(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?>([^<]*)/g)) {
      if (Number(match[2]) >= 60 || !match[4]) continue;
      words.push({ time: Math.max(0, milliseconds(match[1]!, match[2]!, match[3]) + offset), text: match[4] });
    }
    for (const match of line.matchAll(/\[(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?\]/g)) {
      if (Number(match[2]) >= 60) continue;
      const time = Math.max(0, milliseconds(match[1]!, match[2]!, match[3]) + offset);
      const validWords = words.length > 0 && words.every((word, i) => !/\S\s+\S/u.test(word.text) && word.time >= time && (!i || word.time >= words[i - 1]!.time)) &&
        words.map((word) => word.text).join("").trim() === text;
      lines.push({ time, text, ...(validWords ? { words } : {}) });
    }
  }
  return lines.sort((a, b) => a.time - b.time);
}

/** What to show: the timed lines, or the plain ones without a time. */
export function lyricLines(lyrics?: { instrumental?: boolean; syncedLyrics?: string | null; plainLyrics?: string | null } | null): { timed: boolean; lines: LyricLine[] } {
  if (lyrics?.instrumental) return { timed: false, lines: [] };
  const lines = parseLrc(lyrics?.syncedLyrics ?? "");
  if (lines.length) return { timed: true, lines };
  const plain = lyrics?.plainLyrics?.trim();
  return { timed: false, lines: plain ? plain.split(/\r?\n/).map((text) => ({ time: 0, text: text.trim() })) : [] };
}

/** What stands below each line. Every lyrics view shares the choice, and it lasts for the next songs until the app closes. */
export type LyricsUnder = "translation" | "latin" | null;
let under: LyricsUnder = null;
const watchers = new Set<() => void>();
export const lyricsUnder = {
  get: () => under,
  toggle(choice: LyricsUnder) { under = under === choice ? null : choice; for (const watcher of watchers) watcher(); },
  subscribe(watcher: () => void) { watchers.add(watcher); return () => { watchers.delete(watcher); }; },
};

export const translationPath = (id: string, language: string) =>
  `/api/player/lyrics/${encodeURIComponent(id)}/translation?to=${encodeURIComponent(language.split("-")[0] || "en")}`;
const translationSchema = z.object({ lines: z.record(z.string(), z.string()) });
/** Translations by line. None at all means the song already is in the listener's language. */
export const translatedLines = (body: unknown) => new Map(Object.entries(translationSchema.parse(body).lines));

/** The choice as far as this song can follow it, and what to say about a translation that is not there (yet). */
export function underState(wanted: LyricsUnder, canTranslate: boolean, canLatin: boolean, done: boolean, words?: ReadonlyMap<string, string>) {
  const choice = wanted === "translation" ? (canTranslate ? wanted : null) : canLatin ? wanted : null;
  return { choice, failed: choice === "translation" && done && !words,
    note: choice !== "translation" ? null : !done ? "Translating…" : !words ? "Couldn’t translate this song." : words.size ? null : "Already in your language" };
}

/** The words to put under a line; nothing when they would only repeat it. */
export function underLine(choice: LyricsUnder, text: string, translation?: ReadonlyMap<string, string>): string | undefined {
  const words = choice === "latin" ? latin(text) : choice === "translation" ? translation?.get(text) : undefined;
  return words && words.toLowerCase() !== text.toLowerCase() ? words : undefined;
}

/** The line being sung, or -1, and when the one after it starts. */
export function sungLine(lines: LyricLine[], time: number): { index: number; next?: number } {
  const index = lines.findLastIndex((line) => line.time <= time);
  return { index, next: lines[index + 1]?.time };
}

/** The word being sung and how much of it has passed, 0 to 1. The last word lasts until the next line, or a second. */
export function sungWord(words: LyricWord[], lineEnd: number, time: number): { index: number; part: number } {
  let index = -1;
  while (index + 1 < words.length && words[index + 1]!.time <= time) index++;
  if (index < 0) return { index, part: 0 };
  const start = words[index]!.time;
  const end = words[index + 1]?.time ?? Math.min(lineEnd, start + 1000);
  return { index, part: end > start ? Math.min(1, (time - start) / (end - start)) : 1 };
}
