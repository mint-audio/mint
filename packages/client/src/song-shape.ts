import * as z from "zod";

const seconds = z.number().finite().nonnegative();
// Only what the player draws; everything else in an analysis is ignored, and older ones have none of this.
const measured = z.object({
  durationSec: z.number().finite().positive(),
  rhythm: z.object({ beats: z.array(seconds), downbeats: z.array(seconds), confidence: z.number() }).optional(),
  sections: z.array(z.object({ startSec: seconds, endSec: seconds, label: z.string() })).optional(),
  hook: z.object({ startSec: seconds, confidence: z.number() }).nullish(),
});

export type SongShape = {
  /** The parts of the song for the seek bar, each from and to a share (0–1) of its length. Empty when there is only one part. */
  bands: { from: number; to: number; color: string }[];
  /** What the button under the seek bar skips to, with where each one starts in seconds: the choruses, or only the likeliest best bit when Mint isn't sure of a chorus. */
  jump: { label: "Chorus" | "Best bit"; starts: number[] } | null;
  /** Seconds to pulse at; `strong` ones open a bar. Empty when the beat isn't certain. */
  beats: { at: number; strong: boolean }[];
};

export const CHORUS_COLOR = "#ff8ac4";
const COLORS = ["#8fa8ff", "#55d6cf", "#ffbf6b", "#b99aff", "#86d98f"];
/** Faster than this, a pulse on every beat is a flicker, so only each bar's first one is kept. */
const CALM_SEC = 0.42;

/** How a song is built, from its stored analysis; null when Mint doesn't know. */
export function songShape(analysis: unknown): SongShape | null {
  const { data } = measured.safeParse(analysis);
  if (!data) return null;
  const { durationSec, rhythm, hook } = data;
  const sections = (data.sections ?? []).filter(part => part.endSec > part.startSec && part.startSec < durationSec);
  const best = hook && hook.confidence >= 0.6 ? sections.find(part => Math.abs(part.startSec - hook.startSec) < 0.1)?.label : undefined;
  const length = sections.reduce((sum, part) => sum + (part.label === best ? part.endSec - part.startSec : 0), 0);
  // A part that fills most of the song is not a chorus.
  const chorus = length < durationSec * 0.7 ? best : undefined;
  const others = [...new Set(sections.map(part => part.label))].filter(label => label !== chorus);
  const bands = new Set(sections.map(part => part.label)).size < 2 ? [] : sections.map(part => ({
    from: part.startSec / durationSec, to: Math.min(1, part.endSec / durationSec),
    color: part.label === chorus ? CHORUS_COLOR : COLORS[others.indexOf(part.label) % COLORS.length]!,
  }));
  let beats: SongShape["beats"] = [];
  if (rhythm && rhythm.confidence >= 0.5 && rhythm.beats.length > 8) {
    const strong = new Set(rhythm.downbeats), all = rhythm.beats;
    beats = all.map(at => ({ at, strong: strong.has(at) }));
    if ((all.at(-1)! - all[0]!) / (all.length - 1) < CALM_SEC) beats = beats.filter(beat => beat.strong);
  }
  const choruses = bands.length && chorus ? sections.filter((part, i) => part.label === chorus && sections[i - 1]?.label !== chorus).map(part => part.startSec) : [];
  // A best bit at the very start is no use as a jump.
  const jump = choruses.length ? { label: "Chorus" as const, starts: choruses }
    : hook && hook.startSec >= 5 && hook.startSec < durationSec ? { label: "Best bit" as const, starts: [hook.startSec] } : null;
  return { bands, beats, jump };
}

/** Where a tap jumps to: the next one, or the first again after the last. */
export const nextStart = (starts: number[], position: number) => starts.find(at => at > position + 1) ?? starts[0]!;

/** Without news from the player for this long, it may be buffering, so the pulse waits. */
const STALE_MS = 2500;

/**
 * Calls `hit` on every beat. Players report their position only a few times a second, so this counts on
 * between reports; give `at` each new one. It never hits the same beat twice when a report steps back a little.
 */
export function followBeats(beats: SongShape["beats"], hit: (strong: boolean) => void, now: () => number = Date.now) {
  let timer: ReturnType<typeof setTimeout> | undefined, last = -1, lastAt = 0;
  function at(position: number, playing: boolean, speed = 1) {
    clearTimeout(timer);
    if (!playing || !beats.length) return;
    const started = now();
    // The first beat not yet over.
    let low = 0, high = beats.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (beats[middle]!.at < position) low = middle + 1; else high = middle;
    }
    if (low === last && now() - lastAt < 250) low++;
    const wait = () => {
      const beat = beats[low];
      if (!beat) return;
      const due = started + (beat.at - position) * 1000 / speed;
      if (due - started > STALE_MS) return;
      timer = setTimeout(() => {
        // Held back, as in a hidden tab: too late to look right.
        if (now() - due < 120) { last = low; lastAt = now(); hit(beat.strong); }
        low++;
        wait();
      }, Math.max(0, due - now()));
    };
    wait();
  }
  return { at, stop: () => clearTimeout(timer) };
}
