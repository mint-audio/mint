import type { SongSort } from "./playback";

/** Your Library as one mixed list, filtered and sorted the same way in the browser and on the phone. */
export type LibraryKind = "playlist" | "blend" | "album" | "artist" | "station";
export type LibraryFilter = "all" | `${LibraryKind}s`;
export type LibrarySort = "recent" | "alpha";
export type LibraryEntry = {
  kind: LibraryKind; title: string; subtitle: string; pinned: boolean;
  /** Epoch ms when it was last saved or changed; 0 when unknown. */ at: number;
};

/** A server date as epoch ms, or 0 when it is missing or unreadable. */
export function timeMs(value: string | number | Date | null | undefined) {
  if (value === null || value === undefined) return 0;
  const ms = new Date(value).getTime();
  return Number.isFinite(ms) ? ms : 0;
}

/** Everything but a playlist, whose pin is part of its organization. The path is below /api/music. */
export type PinKind = Exclude<LibraryKind, "playlist">;
export const pinPath = (kind: PinKind, id: string) => `pins/${kind}/${encodeURIComponent(id)}`;

/** Tells whether an item is pinned. An older server sends no pins. */
export function pinnedIn(pins: readonly { kind: string; id: string }[] | undefined) {
  const keys = new Set((pins ?? []).map((pin) => `${pin.kind}:${pin.id}`));
  return (kind: PinKind, id: string) => keys.has(`${kind}:${id}`);
}

/** What taking an item out of the library is called in its menu. */
export const removeLabels: Record<PinKind, string> = {
  album: "Remove from Your Library", station: "Remove from Your Library", artist: "Unfollow", blend: "Leave Blend",
};

/** Pinned entries stay first in both orders. */
export function sortLibrary<T extends LibraryEntry>(entries: readonly T[], filter: LibraryFilter, sort: LibrarySort, query: string): T[] {
  const needle = query.trim().toLowerCase();
  const order = (a: T, b: T) => (sort === "alpha" ? 0 : b.at - a.at) || a.title.localeCompare(b.title);
  return entries.filter((entry) => (filter === "all" || `${entry.kind}s` === filter)
    && (!needle || `${entry.title} ${entry.subtitle}`.toLowerCase().includes(needle)))
    .sort((a, b) => Number(b.pinned) - Number(a.pinned) || order(a, b));
}

/** The orders Liked Songs or a playlist offers. The first is the usual one, which needs no `sort`. */
export const songSorts = (likes: boolean): { value: SongSort | ""; label: string }[] => [
  ...(likes ? [{ value: "" as const, label: "Recently added" }]
    : [{ value: "" as const, label: "Playlist order" }, { value: "recent" as const, label: "Recently added" }]),
  { value: "title", label: "Title" }, { value: "artist", label: "Artist" }, { value: "album", label: "Album" },
];
/** A remembered choice, if this list still offers it. */
export const songSort = (likes: boolean, saved: unknown): SongSort | "" => songSorts(likes).find(({ value }) => value === saved)?.value ?? "";

/** The most songs a playlist takes in one request. */
const APPEND_MAX = 1000;
/**
 * Adds songs, none of them twice, to the end of a playlist as it is now. Tries once more when it `changed` meanwhile,
 * but not after a lost reply: the songs may already be in, and playlists allow repeats.
 */
export async function appendSongs(trackIds: readonly string[], { revision, append, changed }: {
  revision(): Promise<number>; append(revision: number, trackIds: string[]): Promise<unknown>; changed(error: unknown): boolean;
}) {
  for (const batch of idBatches([...new Set(trackIds)], APPEND_MAX)) {
    for (let retried = false; ; retried = true) {
      const current = await revision();
      try { await append(current, batch); break; }
      catch (error) { if (retried || !changed(error)) throw error; }
    }
  }
}

/** Splits ids into requests of at most `size`, none of which repeats an id. */
export function idBatches(ids: readonly string[], size: number): string[][] {
  const batches: string[][] = [];
  let batch: string[] = [], seen = new Set<string>();
  for (const id of ids) {
    if (batch.length === size || seen.has(id)) { batches.push(batch); batch = []; seen = new Set(); }
    batch.push(id);
    seen.add(id);
  }
  return batch.length ? [...batches, batch] : batches;
}

/** The images of a playlist's cover: its own picture, else four different albums, else the first album. */
export function coverUrls(playlist: { artworkUrl?: string | null; artworkUrls?: readonly string[] }): string[] {
  if (playlist.artworkUrl) return [playlist.artworkUrl];
  const albums = playlist.artworkUrls ?? [];
  return albums.slice(0, albums.length >= 4 ? 4 : 1);
}

/** "1 song", "2 songs". */
export const plural = (n: number, one: string) => `${n} ${n === 1 ? one : `${one}s`}`;
