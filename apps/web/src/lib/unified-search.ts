import { normalizeSearchText, uniqueRecordingResults } from "@mint/client";
import type { CatalogCollectionAlbum, CatalogSongItem as CatalogSearchSong } from "@mint/client";
import type { PlayerItem } from "./player-protocol";

export { uniqueRecordingResults as uniqueExternalResults };

function catalogIdentity(title: string, artist: string, album = "") {
  return `${normalizeSearchText(title)}\0${normalizeSearchText(artist)}\0${normalizeSearchText(album)}`;
}

export function uniqueCatalogSongs(local: PlayerItem[], songs: CatalogSearchSong[]): CatalogSearchSong[] {
  const seen = new Set(local.filter((item) => item.type === "track")
    .map((item) => catalogIdentity(item.title, item.artist ?? "", item.album)));
  return songs.filter((song) => {
    const identity = catalogIdentity(song.title, song.artist, song.album ?? "");
    if (!song.title.trim() || seen.has(identity)) return false;
    seen.add(identity);
    return true;
  });
}

export function uniqueCatalogAlbums(local: PlayerItem[], albums: CatalogCollectionAlbum[]): CatalogCollectionAlbum[] {
  const seen = new Set(local.filter((item) => item.type === "album")
    .map((item) => catalogIdentity(item.title, item.artist ?? "")));
  return albums.filter((album) => {
    const identity = catalogIdentity(album.title, album.artist);
    if (!album.title.trim() || !album.artist.trim() || seen.has(identity)) return false;
    seen.add(identity);
    return true;
  });
}

const artistParts = (value: string) => value.split(/,|&|\band\b|\bfeat\.?|\bwith\b|;|\//i).map(normalizeSearchText).filter(Boolean);

/**
 * Library albums only hold the songs acquired so far. When the provider returns the same album (same title and a shared artist),
 * the provider album is the complete one, so the partial library copy is dropped in its favour.
 */
export function libraryAlbumsOutsideProvider<T extends Pick<PlayerItem, "title" | "artist">>(
  local: T[], provider: Array<{ title: string; artist?: string }>,
): T[] {
  if (!provider.length) return local;
  return local.filter((album) => {
    const title = normalizeSearchText(album.title);
    const parts = artistParts(album.artist ?? "");
    return !provider.some((candidate) => {
      if (normalizeSearchText(candidate.title) !== title) return false;
      const other = artistParts(candidate.artist ?? "");
      return !parts.length || !other.length || parts.some((part) => other.includes(part)) || other.some((part) => parts.includes(part));
    });
  });
}

export function recordingsOutsideTop<T>(recordings: T[], top: T | null, topRendered: boolean): T[] {
  return topRendered && top ? recordings.filter((recording) => recording !== top) : recordings;
}

function textRelevance(value: string, query: string) {
  const text = normalizeSearchText(value);
  if (text === query) return 100;
  if (text.startsWith(`${query} `)) return 80;
  if (text.includes(query)) return 70;
  const words = text.split(" ");
  const terms = query.split(" ");
  return 60 * terms.filter((term) => words.some((word) => word.startsWith(term))).length / terms.length;
}

export function topSearchResult<T extends Pick<PlayerItem, "title" | "artist" | "type">>(query: string, items: T[]): T | null {
  const normalized = normalizeSearchText(query);
  if (!normalized) return null;
  let best: T | null = null, bestScore = -1;
  for (const item of items) {
    const score = textRelevance(item.title, normalized) +
      (item.type === "track" ? 1 : 0) +
      (item.type !== "artist" ? textRelevance(item.artist ?? "", normalized) / 100 : 0);
    if (score > bestScore) { best = item; bestScore = score; }
  }
  return best;
}

const MAX_BUSY_RETRIES = 2;
const MAX_BUSY_WAIT_SECONDS = 3;

/**
 * Fetches recording search results. The catalog sheds load with a short Retry-After when its small search
 * budget is busy; that is transient, so wait for the hint and retry a bounded number of times before reporting failure.
 */
export async function fetchRecordingSearch(url: string, signal: AbortSignal, fetcher: typeof fetch = fetch,
  wait: (ms: number, signal: AbortSignal) => Promise<void> = defaultWait): Promise<Record<string, any>> {
  for (let attempt = 0; ; attempt++) {
    const response = await fetcher(url, { cache: "no-store", credentials: "same-origin", signal });
    const body = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(typeof body.error === "string" ? body.error : "The music catalog could not be reached.");
    const retryAfter = Number(body.catalog?.retryAfterSeconds);
    if (body.catalog?.status === "unavailable" && attempt < MAX_BUSY_RETRIES && retryAfter >= 1 && retryAfter <= MAX_BUSY_WAIT_SECONDS) {
      await wait(retryAfter * 1000, signal);
      continue;
    }
    return body;
  }
}

function defaultWait(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(resolve, ms);
    signal.addEventListener("abort", () => { clearTimeout(timer); reject(signal.reason); }, { once: true });
  });
}

export function searchResponseIsCurrent(requestQuery: string, activeQuery: string, aborted: boolean) {
  return !aborted && requestQuery === activeQuery;
}
