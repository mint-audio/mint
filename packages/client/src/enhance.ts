// Enhance: songs that fit a playlist, shown mixed into it until you add them. Both apps find, place and keep them alike.
import { shuffleSongs } from "./queue";

const SEEDS = 20, PER_GAP = 2;
type Named = { id: string; artist: string };
/** A song Mint suggests for a playlist, and why. */
export type Pick<T> = { track: T; reason: string };
/** What a device remembers for a playlist. */
export type Enhanced<T> = { on: boolean; picks: Pick<T>[]; hidden: string[] };
export const enhanceKey = (id: string) => `enhance:${id}`;
export function readEnhanced<T>(value: unknown): Enhanced<T> {
  const saved = (value && typeof value === "object" ? value : {}) as Partial<Enhanced<T>>;
  return { on: saved.on === true, picks: Array.isArray(saved.picks) ? saved.picks : [], hidden: Array.isArray(saved.hidden) ? saved.hidden : [] };
}

/** One suggestion for roughly every two songs, capped so a long playlist isn't buried. */
export const mixTarget = (songs: number) => Math.max(3, Math.min(30, Math.ceil(songs / PER_GAP)));

/** Asks for songs like evenly spaced ones of the playlist, so the suggestions reflect all of it; `again` draws a different spread. */
export function enhanceApi(songs: readonly Named[], again: boolean) {
  const pool = again && songs.length > SEEDS ? shuffleSongs(songs) : songs, step = Math.max(1, pool.length / SEEDS);
  const params = new URLSearchParams({ mode: "radio", limit: "50" });
  for (let i = 0; i < Math.min(SEEDS, pool.length); i++) params.append("seed", pool[Math.floor(i * step)]!.id);
  return `/api/music/discover?${params.toString()}`;
}

/** The suggestions of an answer that are new to the playlist. */
export function enhancePicks<T extends Named>(answer: unknown, songs: readonly Named[], hidden: readonly string[], total: number, again: boolean): Pick<T>[] {
  const body = (answer ?? {}) as { explanation?: string; items?: { track: T; reason?: string }[] };
  if (!Array.isArray(body.items)) throw new Error("No songs to suggest.");
  const skip = new Set([...hidden, ...songs.map(({ id }) => id)]), fresh = body.items.filter(({ track }) => !skip.has(track.id));
  const reasons = new Map(fresh.map(({ track, reason }) => [track.id, reason || body.explanation || "Matches your playlist"]));
  const tracks = fresh.map(({ track }) => track);
  return (again ? shuffleSongs(tracks.slice(0, 40)) : tracks).slice(0, mixTarget(total)).map((track) => ({ track, reason: reasons.get(track.id)! }));
}

/** Places one suggestion after every second song; leftovers follow the last song. */
export function mixEntries<S extends { id: string }, T extends { key: string; track: S }>(entries: readonly T[], picks: readonly Pick<S>[]) {
  const merged: (T | { key: string; track: S; reason: string; enhanced: true })[] = [], left = [...picks];
  const place = () => { const pick = left.shift(); if (pick) merged.push({ key: `enhanced:${pick.track.id}`, track: pick.track, reason: pick.reason, enhanced: true }); };
  entries.forEach((entry, index) => { merged.push(entry); if ((index + 1) % PER_GAP === 0) place(); });
  while (left.length) place();
  return merged;
}
export const isEnhanced = (key: string) => key.startsWith("enhanced:");

/** Where the entries of a playlist go so that suggestions just added to its end stay where they were shown; null when they are there already. */
export function keptOrder(shown: readonly { key: string; track: { id: string } }[], before: ReadonlySet<string>, now: readonly { entryId: string; trackId: string }[]): string[] | null {
  const added = new Map<string, string[]>(), live = new Set(now.map(({ entryId }) => entryId)), order: string[] = [];
  for (const { entryId, trackId } of now) if (!before.has(entryId)) added.set(trackId, [...added.get(trackId) ?? [], entryId]);
  for (const { key, track } of shown) {
    const entryId = isEnhanced(key) ? added.get(track.id)?.shift() : live.has(key) ? key : undefined;
    if (entryId) order.push(entryId);
  }
  const placed = new Set(order);
  for (const { entryId } of now) if (!placed.has(entryId)) order.push(entryId);
  return order.some((entryId, index) => now[index]?.entryId !== entryId) ? order : null;
}

export const ENHANCE = { title: "Enhance is on", refresh: "Refresh", keep: "Add all to playlist", off: "Turn off" };
export const enhanceText = (picks: number, loading: boolean, failed: boolean) => loading ? "Finding songs that fit this playlist…"
  : failed ? "No new songs to suggest right now. Add more music to your library and try again."
  : picks ? `${picks} recommended ${picks === 1 ? "song is" : "songs are"} mixed in. They aren’t part of the playlist until you add them.` : "Recommended songs will appear here.";
