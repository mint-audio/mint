import * as z from "zod";

export const playerItemSchema = z.object({
  id: z.string().min(1).max(20_000),
  title: z.string().max(1000),
  type: z.enum(["track", "album", "artist", "playlist"]),
  artist: z.string().max(1000).optional(),
  album: z.string().max(1000).optional(),
  thumb: z.string().max(2048).optional(),
  albumId: z.string().max(20_000).optional(),
  artistId: z.string().max(20_000).optional(),
  playlistSource: z.literal("spotify").optional(),
  duration: z.number().finite().nonnegative().optional(),
  explicit: z.boolean().optional(),
  occurrenceId: z.uuid().optional(),
  queueId: z.union([z.string().regex(/^\d+$/), z.uuid()]).optional(),
});
export type PlayerItem = z.infer<typeof playerItemSchema>;
export const dspSchema = z.object({
  enabled: z.boolean(), preamp: z.number().min(-18).max(0),
  bands: z.array(z.number().min(-12).max(12)).length(10),
  compressor: z.boolean(), crossfade: z.number().min(0).max(12),
  fadeMode: z.enum(["fixed", "smart", "off"]).default("fixed"),
  normalize: z.boolean().default(false), albumSafe: z.boolean().default(true),
  targetLufs: z.number().min(-23).max(-9).default(-16),
  normalizeMode: z.enum(["track", "album", "auto"]).default("auto"),
  limiter: z.boolean().default(true),
  loudnessContour: z.boolean().default(false),
  mono: z.boolean().default(false),
});
export type DspSettings = z.infer<typeof dspSchema>;
export const defaultDsp: DspSettings = {
  enabled: false, preamp: -6, bands: Array(10).fill(0), compressor: false, crossfade: 0,
  fadeMode: "fixed", normalize: false, albumSafe: true, targetLufs: -16,
  normalizeMode: "auto", limiter: true, loudnessContour: false, mono: false,
};
export const eqPresets: Record<string, number[]> = {
  Flat: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  Warm: [3, 3, 2, 1, 0, 0, -1, -1, -2, -2],
  Vocal: [-2, -2, -1, 0, 2, 3, 3, 2, 0, -1],
  "Low listening": [4, 3, 1, 0, -1, 0, 1, 2, 3, 3],
  "Bass boost": [5.5, 4.5, 3, 1, 0, 0, 0, 0.5, 1, 1],
  Acoustic: [2, 1.5, 1, 0.5, 0, 1, 2, 2.5, 2, 1.5],
  Electronic: [4.5, 3.5, 1, -1, -1.5, 0, 1.5, 3, 4, 4.5],
  "Late night": [3.5, 2.5, 1, 0, 1, 1.5, 1, -0.5, -1.5, -2],
};
/** The orders Liked Songs and playlists can be shown and played in. */
export const songSortSchema = z.enum(["recent", "title", "artist", "album"]);
export type SongSort = z.infer<typeof songSortSchema>;
export const collectionSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("library"),
    query: z.string().max(100).optional(),
    filters: z.object({
      artist: z.string().max(200).optional(),
      album: z.string().max(200).optional(),
      codec: z.string().max(100).optional(),
      minYear: z.number().int().min(1000).max(3000).optional(),
      maxYear: z.number().int().min(1000).max(3000).optional(),
      genre: z.string().max(100).optional(),
      mood: z.string().max(100).optional(),
      minBpm: z.number().min(40).max(240).optional(),
      maxBpm: z.number().min(40).max(240).optional(),
      camelotKey: z.string().max(10).optional(),
      vocalType: z.enum(["vocal", "instrumental", "spoken-word"]).optional(),
    }).optional(),
  }),
  z.object({ kind: z.literal("liked") }),
  // An empty ID means all native likes; a UUID narrows the selection to one liked song.
  z.object({ kind: z.literal("native-liked"), id: z.preprocess(
    (value) => value == null ? "" : value, z.union([z.literal(""), z.uuid()]),
  ), sort: songSortSchema.optional() }),
  z.object({ kind: z.literal("playlist"), id: z.uuid(), sort: songSortSchema.optional() }),
  z.object({ kind: z.literal("spotify"), id: z.uuid() }),
  z.object({ kind: z.literal("artist"), id: z.string().max(20_000).regex(/^ar_[A-Za-z0-9_-]+$/) }),
  z.object({ kind: z.literal("album"), id: z.string().max(20_000).regex(/^al_[A-Za-z0-9_-]+$/) }),
]);
export type PlayerCollection = z.infer<typeof collectionSchema>;
export const catalogPageSchema = z.object({
  items: z.array(playerItemSchema).max(2000),
  total: z.number().int().nonnegative(),
  start: z.number().int().nonnegative(),
  title: z.string().optional(),
  artistProfile: z.object({
    status: z.enum(["queued", "fetching", "ready", "not_found", "ambiguous", "failed"]),
    musicBrainzArtistId: z.string().uuid().nullable(),
    profile: z.object({
      artistType: z.string().nullable(),
      area: z.string().nullable(),
      biography: z.string().nullable(),
      biographyUrl: z.string().url().nullable(),
      relatedArtists: z.array(z.object({
        name: z.string(),
        musicBrainzArtistId: z.string().uuid(),
        source: z.enum(["listenbrainz", "musicbrainz"]),
      })),
      listenCount: z.number().int().nonnegative().nullable(),
      listenerCount: z.number().int().nonnegative().nullable(),
      unavailableSources: z.array(z.string()),
    }).nullable(),
    fetchedAt: z.string().datetime().nullable(),
  }).nullable().optional(),
});
export type CatalogPage = z.infer<typeof catalogPageSchema>;
export const playerStateSchema = z.object({
  playing: z.boolean(), loading: z.boolean().optional(), time: z.number().finite().nonnegative(), duration: z.number().finite().nonnegative(),
  volume: z.number().min(0).max(100), shuffle: z.boolean(), repeat: z.number().int().min(0).max(2),
  track: playerItemSchema.nullable(), queue: z.array(playerItemSchema).max(1000),
  queueTotal: z.number().int().nonnegative(), queueOffset: z.number().int().nonnegative(),
  dsp: dspSchema.optional(), dspAvailable: z.boolean().optional(), transitioning: z.boolean().optional(),
  transitionDetail: z.string().optional(), normalizationDb: z.number().finite().optional(),
  playbackFormat: z.enum(["original", "mp3"]).optional(), speed: z.number().min(.5).max(2).optional(),
  /** How much of the singer to keep, in percent. Only present in Sing mode, and never saved. */
  sing: z.number().min(0).max(100).optional(),
  /** In Sing mode: the song plays with the singer on channels of their own, or the server is making that copy. */
  singCopy: z.enum(["waiting", "working", "ready"]).optional(),
  /** The song that was on in the queue before this one, which `back` returns to. */
  earlier: playerItemSchema.optional(),
  /** Sleep timer: UTC milliseconds, END_OF_SONG, or null for none. Missing when this player can't have one. */
  sleepAt: z.number().finite().nullish(),
  /** A sleep timer stopped the music, so only the listener may start it again. */
  slept: z.boolean().optional(),
  /** The song couldn't be played; Play tries again. */
  failed: z.boolean().optional(),
});
/** Where the voice starts when someone taps Sing: a quiet guide to follow. */
export const SING_VOICE = 20;
export type PlayerState = z.infer<typeof playerStateSchema>;
export type MusicView = "home" | "library" | "search" | "now-playing";
export const queueContextSchema = z.object({
  id: z.uuid(), total: z.number().int().nonnegative(), revision: z.number().int().positive(),
  offset: z.number().int().nonnegative(), position: z.number().int().nonnegative(), shuffle: z.boolean(),
});
export type QueueContext = z.infer<typeof queueContextSchema>;
export const queuePageSchema = z.object({ context: queueContextSchema, items: z.array(playerItemSchema).max(100),
  /** After a clear: what to restore the songs from. */ cleared: z.uuid().optional() });
export type QueuePage = z.infer<typeof queuePageSchema>;
export const queueOpenSchema = z.object({ collection: collectionSchema, shuffle: z.boolean(), shuffleMode: z.enum(["spread", "random", "mix"]).optional(), trackId: z.uuid().optional(), occurrenceId: z.uuid().optional() });
export const queueEditSchema = z.discriminatedUnion("action", [
  z.object({ action: z.literal("shuffle"), enabled: z.boolean(), mode: z.enum(["spread", "random", "mix"]).optional() }),
  z.object({ action: z.literal("remove"), entryId: z.uuid() }),
  z.object({ action: z.literal("move"), entryId: z.uuid(), before: z.uuid(), after: z.boolean().optional() }),
  z.object({ action: z.literal("clear") }),
  z.object({ action: z.literal("restore"), from: z.uuid() }),
  z.object({ action: z.literal("append"), trackIds: z.array(z.uuid()).min(1).max(5000), next: z.boolean() }),
  z.object({ action: z.literal("append-collection"), collection: collectionSchema, next: z.boolean() }),
]);
export type QueueEdit = z.infer<typeof queueEditSchema>;
export type PlayerCommand =
  | { action: "play" | "next-in-queue" | "add-to-queue"; item: PlayerItem; shuffle?: boolean }
  | { action: "collection"; collection: PlayerCollection; shuffle: boolean; /** With `shuffle`: in an order that flows. */ mix?: boolean; id?: string; occurrenceId?: string }
  | { action: "context"; context: QueueContext; position: number; paused: boolean; repeat: number }
  | { action: "dsp"; settings: DspSettings }
  | { action: "items"; items: PlayerItem[]; index?: number; position?: number; paused?: boolean; shuffle?: boolean; repeat?: number; /** Songs of a Jam or another device, which are never a queue to go back to. */ shared?: boolean }
  | { action: "pause" | "resume" }
  | { action: "format"; format: "original" | "mp3" }
  /** Puts the coming songs in an order where each flows into the next. Turning shuffle off brings the old order back. */
  | { action: "mix" }
  | { action: "toggle" | "previous" | "next" | "shuffle" | "repeat" | "clear" | "restore" | "back" | "state" }
  | { action: "seek" | "volume" | "speed"; value: number }
  | { action: "sing"; value: number | null }
  /** Minutes, END_OF_SONG, or 0 for off. */
  | { action: "sleep"; value: number }
  | { action: "skip" | "remove"; queueId: string }
  | { action: "move"; queueId: string; before: string; /** Behind that song instead. */ after?: boolean };

function identity(value: string) {
  const bytes = new TextEncoder().encode(value);
  return btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join("")).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
export const albumPlayerId = (artist: string, album: string) => `al_${identity(JSON.stringify([artist, album]))}`;
export const artistPlayerId = (artist: string) => `ar_${identity(artist)}`;

const joined = /,\s+|\s+&\s+|\s+(?:feat\.?|ft\.?|featuring|with)\s+/i;
const listJoined = /,\s+|\s+(?:feat\.?|ft\.?|featuring)\s+/i;

/**
 * Splits a credit line like "A, B & C" into artists. When catalog ids are known the split is trusted only if the counts
 * match (so "Simon & Garfunkel" stays whole); otherwise only list separators split, and "Tyler, The Creator" is kept together.
 */
export function splitArtists(artist: string, ids: readonly string[] = []): string[] {
  const whole = artist.trim();
  if (!whole) return [];
  const parts = whole.split(joined).map((part) => part.trim()).filter(Boolean);
  if (ids.length > 1 && parts.length === ids.length) return parts;
  if (ids.length > 0) return [whole];
  const merged: string[] = [];
  for (const part of whole.split(listJoined).map((value) => value.trim()).filter(Boolean)) {
    if (merged.length && /^the\s/i.test(part)) merged[merged.length - 1] += `, ${part}`;
    else merged.push(part);
  }
  return merged.length ? merged : [whole];
}

/** Everybody credited on a song, each with the id of their own page. Where a catalog gave ids, those decide. */
export function creditedArtists({ artist, artistId, artistIds }: { artist?: string; artistId?: string; artistIds?: readonly string[] }): { name: string; id: string }[] {
  const ids = artistIds?.length ? artistIds : artistId && !artistId.startsWith("ar_") ? [artistId] : [];
  const names = splitArtists(artist ?? "", ids);
  return names.map((name, index) => ({ name, id: ids.length === names.length ? ids[index]! : names.length === 1 && artistId || artistPlayerId(name) }));
}

/** Where a song of the library leads: the page of its first artist, and its album if it has one. */
export const libraryLinks = (artist: string, album?: string | null) => ({
  artistId: artist.trim() ? artistPlayerId(splitArtists(artist)[0] ?? artist) : undefined,
  albumId: album ? albumPlayerId(artist, album) : undefined,
});

/** Decodes artist/album player ids back to names so catalog-only pages can show a title before anything is imported. */
export function collectionIdentity(id: string): { artist: string; album?: string } | null {
  const match = /^(ar|al)_([A-Za-z0-9_-]{1,8000})$/.exec(id);
  if (!match) return null;
  try {
    const base64 = match[2]!.replace(/-/g, "+").replace(/_/g, "/");
    const binary = atob(base64 + "=".repeat((4 - base64.length % 4) % 4));
    const text = decodeURIComponent(Array.from(binary, (char) => `%${char.charCodeAt(0).toString(16).padStart(2, "0")}`).join(""));
    if (match[1] === "ar") return text.trim() ? { artist: text } : null;
    const parsed: unknown = JSON.parse(text);
    return Array.isArray(parsed) && parsed.length === 2 && typeof parsed[0] === "string" && typeof parsed[1] === "string" && parsed[0].trim() && parsed[1].trim()
      ? { artist: parsed[0], album: parsed[1] } : null;
  } catch { return null; }
}

export function trackPlayerItem(track: { id: string; title: string; artist: string; album: string | null; artworkUrl: string; explicit?: boolean }): PlayerItem {
  return { id: track.id, type: "track",
    title: track.title, artist: track.artist, album: track.album ?? undefined, thumb: track.artworkUrl || undefined, explicit: track.explicit || undefined,
    albumId: albumPlayerId(track.artist, track.album ?? ""), artistId: artistPlayerId(track.artist) };
}
