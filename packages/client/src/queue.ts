import type { ShuffleMode } from "./sound";

/** Autoplay: similar songs join a queue that is about to run out, unless the listener repeats it. */
export const needsMore = ({ playing, repeat, remaining }: { playing: boolean; repeat: number; remaining: number }) =>
  playing && repeat === 0 && remaining < 2;

/** A queue heard for less than this was likely a stray tap, so the one before it is still the one to go back to. */
export const BRIEF_QUEUE_MS = 30_000;

/** How many of the last songs never come straight back, however small the library. */
const RECENT = 25;

/** The best `count` of the similar songs: ones the queue hasn't had, or in a small library ones not heard lately. */
export function pickNext<T extends { id: string }>(similar: readonly T[], queue: readonly { id: string }[], count: number): T[] {
  const had = new Set(queue.map((song) => song.id)), recent = new Set(queue.slice(-RECENT).map((song) => song.id));
  const songs = [...new Map(similar.map((song) => [song.id, song])).values()];
  return [...songs.filter((song) => !had.has(song.id)), ...songs.filter((song) => had.has(song.id) && !recent.has(song.id))].slice(0, count);
}

/**
 * Shuffles so items sharing a group (an artist, an album) are spread evenly instead of clumping: each group is
 * shuffled, then every member takes a random spot inside its own evenly sized slot of the whole list.
 */
export function spreadShuffled<T>(items: readonly T[], group: (item: T) => string, random = Math.random): T[] {
  const groups = new Map<string, T[]>();
  for (const item of items) {
    const key = group(item).trim().toLowerCase();
    const list = groups.get(key);
    if (list) list.push(item); else groups.set(key, [item]);
  }
  const keyed: { item: T; key: number }[] = [];
  for (const members of groups.values()) {
    const order = members.slice();
    for (let i = order.length - 1; i > 0; i--) {
      const j = Math.floor(random() * (i + 1));
      [order[i], order[j]] = [order[j]!, order[i]!];
    }
    order.forEach((item, index) => keyed.push({ item, key: (index + random()) / order.length }));
  }
  return keyed.sort((a, b) => a.key - b.key).map((entry) => entry.item);
}

type Song = { artist?: string | null; album?: string | null };

let style: ShuffleMode = "spread";
/** The listener's choice for `shuffleSongs` on this device. */
export const setShuffleStyle = (mode: ShuffleMode) => { style = mode; };

/** Shuffles songs with each artist spread out, or the albums when they are all by one artist. Completely at random if the listener prefers that. */
export function shuffleSongs<T extends Song>(songs: readonly T[], random = Math.random): T[] {
  if (style === "random") return spreadShuffled(songs, () => "", random);
  const key = songs.some((song) => song.artist !== songs[0]!.artist) ? "artist" : "album";
  return spreadShuffled(songs, (song) => song[key] ?? "", random);
}

/** Mix it: the most songs put in order at once. Longer lists keep the rest as it was. */
const MIX_LIMIT = 500;

/** Track ids in an order where each song flows into the next, starting with the first. `post` sends JSON to the server. */
export async function mixOrder(songs: readonly { id: string }[], post: (path: string, body: object) => Promise<{ ids: string[] }>): Promise<string[]> {
  const ids = songs.slice(0, MIX_LIMIT).map((song) => song.id);
  return ids.length < 3 ? ids : (await post("/api/player/djx/order", { ids, flow: "smooth", size: ids.length })).ids;
}

/** Songs in the order of `ids`. Songs it doesn't name follow as they were. */
export function inOrder<T extends { id: string }>(songs: readonly T[], ids: readonly string[]): T[] {
  const left = new Map<string, T[]>();
  for (const song of songs) left.set(song.id, [...(left.get(song.id) ?? []), song]);
  const placed = ids.flatMap((id) => left.get(id)?.shift() ?? []), done = new Set(placed);
  return [...placed, ...songs.filter((song) => !done.has(song))];
}
