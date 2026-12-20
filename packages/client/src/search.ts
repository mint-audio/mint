/** Search, for both apps: what was opened from it, playlists by name, songs by a line of their lyrics, and song credits. */
import { playerItemSchema, type PlayerItem } from "./playback";
import { normalizeSearchText } from "./search-identity";

export const searchFilters = ["All", "Songs", "Artists", "Albums", "Playlists", "People"] as const;
export type SearchFilter = typeof searchFilters[number];
/** What each filter looks up beyond the library. */
export const filterKind = { All: null, Songs: "song", Artists: "artist", Albums: "album", Playlists: "playlist", People: null } as const;

export type RecentPick = {
  /** A song's id in Mint, or its video when it was not in the library. */
  id: string;
  kind: "artist" | "album" | "song" | "playlist";
  title: string;
  /** The artist, for an album or song. */
  subtitle: string;
  thumb: string | null;
  /** The page in the browser; songs play instead. */
  href?: string | null;
};
const most = 12;
const kinds = ["artist", "album", "song", "playlist"];

const valid = (value: unknown): value is RecentPick => {
  const pick = value as RecentPick;
  return !!pick && typeof pick === "object" && typeof pick.id === "string" && typeof pick.title === "string" &&
    typeof pick.subtitle === "string" && kinds.includes(pick.kind) &&
    (pick.thumb === null || typeof pick.thumb === "string") && (pick.href == null || typeof pick.href === "string");
};
export const recentPicks = (stored: unknown): RecentPick[] => Array.isArray(stored) ? stored.filter(valid).slice(0, most) : [];
export const withoutPick = (picks: RecentPick[], gone: Pick<RecentPick, "id" | "kind">) =>
  picks.filter((pick) => pick.id !== gone.id || pick.kind !== gone.kind);
/** Newest first; opening something again moves it to the top. */
export const withPick = (picks: RecentPick[], pick: RecentPick) => [pick, ...withoutPick(picks, pick)].slice(0, most);
export function pickSubtitle({ kind, subtitle }: RecentPick) {
  const label = kind === "artist" ? "Artist" : kind === "album" ? "Album" : kind === "playlist" ? "Playlist" : "Song";
  return kind === "artist" || kind === "playlist" || !subtitle ? label : `${label} · ${subtitle}`;
}
export const pickVideo = (pick: RecentPick) => pick.kind === "song" && /^[A-Za-z0-9_-]{11}$/.test(pick.id) ? pick.id : null;

/** A search that finds this one song, so that the server can check it however far down a list it was found. */
export const songSearch = (title: string, artist?: string | null) =>
  [...`${title} ${artist ?? ""}`.replace(/\s+/g, " ").trim()].slice(0, 60).join("").trim();

/** Playlists with every typed word in their name, those that start with the first one first. */
export function findPlaylists<T extends { title: string }>(playlists: readonly T[], typed: string): T[] {
  const query = normalizeSearchText(typed), words = query.split(" ");
  if (!query) return [];
  const starts = (title: string) => Number(normalizeSearchText(title).startsWith(words[0]!));
  return playlists.filter(({ title }) => {
    const name = ` ${normalizeSearchText(title)}`;
    return words.every((word) => name.includes(` ${word}`));
  }).sort((a, b) => starts(b.title) - starts(a.title));
}

/** Empty for fewer than three words: those are names, not remembered lines. */
export const lyricsSearchPath = (typed: string) =>
  normalizeSearchText(typed).split(" ").length < 3 ? "" : `/api/player/lyrics/search?q=${encodeURIComponent(typed)}`;
export type LyricMatch = { item: PlayerItem; line: string; /** Null when the lyrics have no times. */ positionMs: number | null };
export function lyricMatches(body: unknown): LyricMatch[] {
  const songs = (body as { songs?: unknown } | null)?.songs;
  return (Array.isArray(songs) ? songs : []).flatMap((song: { item?: unknown; line?: unknown; positionMs?: unknown } | null) => {
    const item = playerItemSchema.safeParse(song?.item);
    return item.success && typeof song?.line === "string"
      ? [{ item: item.data, line: song.line, positionMs: typeof song.positionMs === "number" ? song.positionMs : null }] : [];
  }).slice(0, 3);
}

export type SongCredit = { role: string; names: string[] };
export const creditsPath = (id: string) => `/api/player/credits/${encodeURIComponent(id)}`;
export function songCredits(body: unknown): SongCredit[] {
  const credits = (body as { credits?: unknown } | null)?.credits;
  return (Array.isArray(credits) ? credits : []).filter((credit: SongCredit | null): credit is SongCredit =>
    !!credit && typeof credit.role === "string" && Array.isArray(credit.names) && credit.names.length > 0 && credit.names.every((name) => typeof name === "string"));
}
