import { originSchema, pluginResults, pluginSearchPath, type PluginKind, currentSources, onlyLibrary } from "@mint/client/plugins";
import { pictureHosts, pluginPicture } from "@mint/client/picture";
import { alsoField } from "@mint/client/plugin-links";
import * as z from "zod";
import { playerItemSchema } from "../lib/player-protocol";

export type CatalogSource = "ytmusic" | "musicbrainz" | "spotify";
export type CatalogKind = "song" | "album" | "artist";
const text = z.string().max(2048);
const uuid = z.uuid();
const albumKey = z.string().regex(/^musicbrainz:global:album:[0-9a-f-]{36}$/)
  .refine((value) => uuid.safeParse(value.slice("musicbrainz:global:album:".length)).success);
/** A picture from a plugin by way of Mint, or a provider's: bounded https on the fixed image hosts of the catalog (no userinfo or port). */
export function safeThumbnailUrl(value: unknown): string | null {
  if (typeof value === "string" && pluginPicture(value)) return value;
  if (typeof value !== "string" || value.length > 2048 || !/^[\x21-\x7e]+$/.test(value) || !value.startsWith("https://")) return null;
  const host = value.slice("https://".length).split(/[/?#]/, 1)[0] ?? "";
  if (!pictureHosts.has(host)) return null;
  try {
    const url = new URL(value);
    return url.protocol === "https:" && url.hostname === host && !url.port && !url.username && !url.password ? value : null;
  } catch {
    return null;
  }
}
const libraryState = z.object({ trackId: uuid, stage: z.string().min(1).max(64), progress: z.number().min(0).max(1) })
  .nullable().optional().catch(null).transform((value) => value ?? null);
const thumbnail = z.unknown().optional().transform(safeThumbnailUrl);
const row = z.object({ key: z.string().max(200), kind: z.enum(["artist", "album"]).optional(), provider_id: z.string().min(1).max(128), title: text.min(1), artist: text, album: text.nullable(),
  music_video_type: text.nullable().optional().default(null), duration_seconds: z.number().nullable().optional().default(null),
  artist_ids: z.array(z.string().max(128)).max(100).optional().default([]), thumbnail_url: thumbnail,
  library: libraryState, explicit: z.boolean().optional().catch(undefined), also: alsoField });
const page = z.object({ source: z.enum(["ytmusic", "musicbrainz", "spotify"]), results: z.array(row).max(20), has_more: z.boolean(),
  /** Asks for the results after these. */
  next: z.string().min(1).max(3000).optional().catch(undefined),
  /** A better spelling of the search, when there is one. */
  corrected: z.string().min(1).max(256).optional().catch(undefined) });
const ytId = z.string().regex(/^(?:MPLA)?UC[a-zA-Z0-9_-]*$/).max(128);
const ytAlbumId = z.string().regex(/^MPRE[A-Za-z0-9_-]{1,60}$/);
/** Browse IDs that can be opened as Mint artist/album pages. */
export const artistIdPattern = /^(?:MPLA)?UC[A-Za-z0-9_-]{1,124}$/;
export const albumIdPattern = /^MPRE[A-Za-z0-9_-]{1,60}$/;
const videoIdPattern = /^[A-Za-z0-9_-]{11}$/;
const optionalVideoId = z.unknown().optional().transform((value) => typeof value === "string" && videoIdPattern.test(value) ? value : null);
const optionalDuration = z.unknown().optional().transform((value) =>
  typeof value === "number" && Number.isInteger(value) && value > 0 && value <= 86_400 ? value : null);
const optionalText = text.nullable().optional().catch(null).transform((value) => value ?? null);
const artistIds = z.array(z.string().max(128)).max(100).optional().catch([])
  .transform((ids) => (ids ?? []).filter((id) => artistIdPattern.test(id)));
const origin = originSchema.nullable().optional().catch(null);
const ytItem = z.object({ origin, source: z.literal("ytmusic"), kind: z.enum(["artist", "album", "song", "video"]),
  provider_id: z.string().regex(/^[a-zA-Z0-9_-]+$/).max(128), title: text.min(1), artist: text.nullable(), album: text.nullable(),
  thumbnail_url: thumbnail, video_id: optionalVideoId, duration_seconds: optionalDuration, artist_ids: artistIds,
  music_video_type: optionalText,
  /** The server's verdict; `null` only when an older server omits it. */
  importable: z.boolean().nullable().optional().catch(null).transform((value) => value ?? null), library: libraryState, explicit: z.boolean().optional().catch(undefined), year: optionalText, also: alsoField,
  album_type: z.enum(["album", "single", "ep"]).nullable().optional().catch(null).transform((value) => value ?? null) });
const ytArtist = z.object({ source: z.literal("ytmusic"), browse_id: ytId, name: text.min(1), thumbnail_url: thumbnail, items: z.array(ytItem).max(1000), complete: z.literal(false),
  /** Only a plugin says these. */ origin, description: text.nullable().optional().catch(null) });
const ytAlbumTrack = z.object({ origin, position: z.number().int().positive().max(10_000).nullable().optional().catch(null).transform((value) => value ?? null),
  title: text.min(1), video_id: optionalVideoId, duration_seconds: optionalDuration, artist: optionalText, artist_ids: artistIds,
  thumbnail_url: thumbnail, importable: z.boolean().optional().catch(false).transform((value) => value === true), library: libraryState, explicit: z.boolean().optional().catch(undefined), also: alsoField });
const ytAlbum = z.object({ source: z.literal("ytmusic"), browse_id: ytAlbumId, title: text.min(1), artist: optionalText, artist_ids: artistIds,
  year: optionalText, album_type: optionalText, thumbnail_url: thumbnail, complete: z.boolean().optional().catch(false), origin, description: text.nullable().optional().catch(null), also: alsoField,
  tracks: z.array(ytAlbumTrack).max(500),
  /** For a folder of a plugin linked to this album: its files that aren't on the album. */
  folder: z.array(ytAlbumTrack).max(500).optional().catch([]).transform((tracks) => tracks ?? []) });
export type CatalogRow = z.infer<typeof row>;
const ytArtistSongs = z.object({ source: z.literal("ytmusic"), browse_id: ytId, name: text.min(1),
  songs_browse_id: z.string().regex(/^VL[A-Za-z0-9_-]{10,80}$/).nullable().optional().catch(null).transform((value) => value ?? null),
  complete: z.boolean(), songs: z.array(ytItem).max(500) });
const ytArtistReleases = z.object({ source: z.literal("ytmusic"), browse_id: ytId, name: text.min(1), complete: z.boolean(), items: z.array(ytItem).max(500) });
export type YtArtistReleases = z.infer<typeof ytArtistReleases>;
export type YtArtist = z.infer<typeof ytArtist>;
export type YtArtistSongs = z.infer<typeof ytArtistSongs>;
export type YtArtistItem = z.infer<typeof ytItem>;
export type YtAlbum = z.infer<typeof ytAlbum>;
export type YtAlbumTrack = z.infer<typeof ytAlbumTrack>;
export type LibraryState = NonNullable<z.infer<typeof libraryState>>;

/** Mint's own answer to adding or following a song; without one, Mint couldn't be reached. */
export class AcquisitionError extends Error {
  constructor(message: string, readonly status: number) { super(message); }
}

async function request(path: string, init: RequestInit, fetcher: typeof fetch, acquisition = false, timeoutMs = 15000) {
  init.signal?.throwIfAborted();
  const response = await fetcher(path, {
    ...init, credentials: "same-origin", mode: "cors", cache: "no-store",
    redirect: "error", signal: init.signal ? AbortSignal.any([init.signal, AbortSignal.timeout(timeoutMs)]) : AbortSignal.timeout(timeoutMs),
  });
  if (response.status === 401 && typeof window !== "undefined") window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok) {
    if (response.status === 401) throw new Error("Your session has expired.");
    if (acquisition) {
      const body: unknown = await response.json().catch(() => null);
      if (body && typeof body === "object" && "error" in body && typeof body.error === "string") throw new AcquisitionError(body.error.slice(0, 2048), response.status);
      throw new AcquisitionError("Import is unavailable. Try again later.", response.status);
    }
    if (response.status === 409) throw new Error("The snapshot changed or the selected occurrence requires review. Reload the tracklist.");
    if (response.status === 429) throw new Error("Too many requests. Try again later.");
    if (response.status === 404) throw new Error("This music isn’t available here.");
    throw new Error("This music is unavailable right now. Try again later.");
  }

  return response.json() as Promise<unknown>;
}

export type CobaltSource = { id: string; music_video_type?: string | null; duration_seconds?: number | null; artist_ids?: string[] };
/** Official audio: the catalog's art tracks (ATV) and official music videos (OMV). */
export const officialAudioTypes: ReadonlySet<string> = new Set(["MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_OMV"]);
export function importable(source: CobaltSource) {
  return /^[A-Za-z0-9_-]{11}$/.test(source.id) && officialAudioTypes.has(source.music_video_type ?? "") &&
    Number.isInteger(source.duration_seconds) && source.duration_seconds! >= 1 && source.duration_seconds! <= 3600 &&
    !!source.artist_ids?.length && source.artist_ids.every((id) => /^(?:MPLA)?UC[A-Za-z0-9_-]{22}$/.test(id));
}

const cobaltOutcome = z.object({ trackId: uuid, stage: z.string().min(1), needsQueue: z.boolean() });
const cobaltStatus = z.object({ trackId: uuid, stage: z.string().min(1), progress: z.number().min(0).max(1),
  error: text.nullable(), detail: text.nullable() });
export type CobaltStatus = z.infer<typeof cobaltStatus>;

/** Where a song was found; the server re-reads that context and admits only verified art-tracks. */
export type SongContext = { query: string } | { albumId: string } | { artistId: string } | { chartId: string };

function validContext(context: SongContext) {
  if ("query" in context) return !!context.query.trim() && new TextEncoder().encode(context.query).length <= 256 &&
    !/[\u0000-\u001f\u007f]/u.test(context.query);
  if ("albumId" in context) return albumIdPattern.test(context.albumId);
  if ("chartId" in context) return /^(global|[a-z]{2})$/.test(context.chartId);
  return artistIdPattern.test(context.artistId);
}

/** Pin the selected upstream song in its listing context; never substitute a guessed video or recording identity. */
export async function requestSong(context: SongContext, videoId: string, signal?: AbortSignal, fetcher: typeof fetch = fetch, background = false) {
  if (!validContext(context) || !videoIdPattern.test(videoId)) throw new Error("This song can’t be added.");
  const body = "query" in context ? { query: context.query, videoId } : "albumId" in context
    ? { albumId: context.albumId, videoId } : "chartId" in context ? { chartId: context.chartId, videoId } : { artistId: context.artistId, videoId };
  const result = cobaltOutcome.safeParse(await request("/api/music/acquisition/cobalt", {
    method: "POST", headers: { "content-type": "application/json" }, signal,
    // Fetched ahead of playback: songs somebody is waiting for go first.
    body: JSON.stringify(background ? { ...body, background } : body),
  }, fetcher, true));
  if (!result.success) throw new Error("Couldn’t confirm the song was added. Try again.");
  return result.data;
}

const albumOutcome = z.object({ albumId: ytAlbumId, tracks: z.array(z.object({ videoId: z.string().regex(videoIdPattern),
  trackId: uuid.nullable(), stage: z.string().min(1).max(64).nullable(), error: text.nullable() })).max(100) });
export type CobaltAlbumOutcome = z.infer<typeof albumOutcome>;

/** Admits every verified track of one album; idempotent on the server. */
export async function requestCobaltAlbum(albumId: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!albumIdPattern.test(albumId)) throw new Error("This album can’t be added.");
  const result = albumOutcome.safeParse(await request("/api/music/acquisition/cobalt/album", {
    method: "POST", headers: { "content-type": "application/json" }, signal, body: JSON.stringify({ albumId }),
  }, fetcher, true));
  if (!result.success || result.data.albumId !== albumId) throw new Error("Couldn’t confirm the album was added. Try again.");
  return result.data;
}

/** Looks up playable library items for imported tracks; missing IDs are simply absent. */
export async function cobaltPlayerItems(trackIds: string[], signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  const ids = [...new Set(trackIds)].filter((id) => uuid.safeParse(id).success).slice(0, 100);
  const items = new Map<string, z.infer<typeof playerItemSchema>>();
  if (!ids.length) return items;
  const body = await request("/api/player/items", {
    method: "POST", signal, headers: { "content-type": "application/json" }, body: JSON.stringify({ ids }),
  }, fetcher, true);
  const result = z.object({ items: z.array(z.unknown()).max(500) }).safeParse(body);
  for (const raw of result.success ? result.data.items : []) {
    const item = playerItemSchema.safeParse(raw);
    if (item.success && item.data.type === "track" && ids.includes(item.data.id)) items.set(item.data.id, item.data);
  }
  return items;
}

/** The listener is waiting on this song: move its queued download to the front. Best effort. */
export async function prioritizeSong(trackId: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!uuid.safeParse(trackId).success) return;
  await request(`/api/music/acquisition/cobalt/${trackId}/prioritize`, { method: "POST", signal }, fetcher, true).catch(() => null);
}

export async function fetchCobaltStatus(trackId: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!uuid.safeParse(trackId).success) throw new Error("Invalid import selection.");
  const result = cobaltStatus.safeParse(await request(`/api/music/acquisition/cobalt/${trackId}`, { method: "GET", signal }, fetcher, true));
  if (!result.success || result.data.trackId !== trackId) throw new Error("Import status could not be verified.");
  return result.data;
}

export async function cobaltPlayerItem(trackId: string, signal: AbortSignal, fetcher: typeof fetch = fetch) {
  const body = await request("/api/player/items", {
    method: "POST", signal, headers: { "content-type": "application/json" }, body: JSON.stringify({ ids: [trackId] }),
  }, fetcher, true);
  signal.throwIfAborted();
  const result = z.object({ items: z.array(playerItemSchema) }).safeParse(body);
  const item = result.success ? result.data.items.find((item) => item.id === trackId && item.type === "track") : undefined;
  if (!item) throw new Error("Playback is not available yet. Retry checking availability.");
  return item;
}

/** Waits between two status checks. The phone brings its own, because Android holds timers back while it is locked. */
export type Pause = (ms: number, signal: AbortSignal) => Promise<void>;
const pauseOnTimer: Pause = (ms, signal) => new Promise<void>((resolve, reject) => {
  const abort = () => { clearTimeout(timer); reject(signal.reason); };
  const timer = setTimeout(() => { signal.removeEventListener("abort", abort); resolve(); }, ms);
  signal.addEventListener("abort", abort, { once: true });
  if (signal.aborted) { signal.removeEventListener("abort", abort); abort(); }
});

export async function followSong(trackId: string, signal: AbortSignal, onStatus: (status: CobaltStatus) => void,
  fetcher: typeof fetch = fetch, intervalMs = 2000, maxChecks = 150, pause: Pause = pauseOnTimer) {
  for (let check = 0; check < maxChecks; check++) {
    signal.throwIfAborted();
    const status = await fetchCobaltStatus(trackId, signal, fetcher);
    signal.throwIfAborted();
    onStatus(status);
    signal.throwIfAborted();
    if (status.stage === "failed") throw new Error(status.error || status.detail || "Import failed. No playable audio was returned.");
    if (status.stage === "ready") return cobaltPlayerItem(trackId, signal, fetcher);
    await pause(intervalMs, signal);
  }
  throw new Error("Import is still processing. Retry checking progress.");
}

/** `mixed` finds artists and albums with one lookup; each row then says which `kind` it is. */
export async function searchCatalog(query: string, source: CatalogSource, kind: CatalogKind | "mixed", country: string, signal?: AbortSignal, fetcher: typeof fetch = fetch, next?: string) {
  const normalized = query.trim().replace(/\s+/gu, " ");
  if (!normalized || new TextEncoder().encode(normalized).length > 256 || /[\u0000-\u001f\u007f]/u.test(query)) throw new Error("Enter a search of up to 256 bytes without control characters.");
  if (kind === "album" && source === "spotify" || (kind === "artist" || kind === "mixed") && source !== "ytmusic") throw new Error("This search isn’t available there.");
  if (source === "spotify" && !/^[a-z]{2}$/.test(country)) throw new Error("Enter a two-letter lowercase Spotify market.");
  const params = new URLSearchParams({ q: normalized, source, kind });
  if (source === "spotify") params.set("country", country);
  if (next) params.set("page", next);
  const result = page.safeParse(await request(`/api/music/catalog/search?${params}`, { method: "GET", signal }, fetcher));
  if (!result.success || result.data.source !== source ||
    (kind === "mixed" && result.data.results.some((item) => !item.kind || (item.kind === "album" && !albumIdPattern.test(item.provider_id)))) ||
    (kind === "album" && result.data.results.some((item) => source === "ytmusic"
    ? !albumIdPattern.test(item.provider_id)
    : !albumKey.safeParse(item.key).success || item.key !== `musicbrainz:global:album:${item.provider_id}`))) {
    throw new Error("Catalog returned an invalid response.");
  }
  return result.data;
}

/** One page of what plugins find. */
export async function searchPlugins(query: string, kind: PluginKind | "all", signal?: AbortSignal, next?: string, fetcher: typeof fetch = fetch) {
  return pluginResults(await request(pluginSearchPath(query, kind, next), { method: "GET", signal }, fetcher, false, 20_000));
}

export async function loadArtist(id: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!ytId.safeParse(id).success) throw new Error("Invalid artist selection.");
  const result = ytArtist.safeParse(await request(`/api/music/catalog/ytmusic/artist/${id}`, { method: "GET", signal }, fetcher));
  if (!result.success || result.data.browse_id !== id) throw new Error("Artist details could not be verified.");
  return result.data;
}

/** Every song the catalog lists for an artist (its "Top songs" playlist), most popular first. */
export async function loadArtistSongs(id: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!ytId.safeParse(id).success) throw new Error("Invalid artist selection.");
  // A cold fetch walks several upstream playlist pages; the server bounds it at 30 seconds.
  const result = ytArtistSongs.safeParse(await request(`/api/music/catalog/ytmusic/artist/${id}/songs`, { method: "GET", signal }, fetcher, false, 35_000));
  if (!result.success || result.data.browse_id !== id) throw new Error("This artist’s songs could not be verified.");
  return { ...result.data, songs: result.data.songs.filter((song) => song.kind === "song") };
}

/** Every album, single and EP of an artist, newest first. */
export async function loadArtistReleases(id: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!ytId.safeParse(id).success) throw new Error("Invalid artist selection.");
  const result = ytArtistReleases.safeParse(await request(`/api/music/catalog/ytmusic/artist/${id}/releases`, { method: "GET", signal }, fetcher, false, 35_000));
  if (!result.success || result.data.browse_id !== id) throw new Error("This artist’s releases could not be verified.");
  return { ...result.data, items: result.data.items.filter((item) => item.kind === "album") };
}

export async function loadAlbum(id: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!albumIdPattern.test(id)) throw new Error("Invalid album selection.");
  const result = ytAlbum.safeParse(await request(`/api/music/catalog/ytmusic/album/${id}`, { method: "GET", signal }, fetcher));
  if (!result.success || result.data.browse_id !== id) throw new Error("Album details could not be verified.");
  return result.data;
}

function validName(value: string) {
  return !!value.trim() && new TextEncoder().encode(value).length <= 512 && !/[\u0000-\u001f\u007f]/u.test(value);
}

/** Resolves a library artist name to its artist page, or null when no confident match exists. */
export async function loadLibraryArtistLink(name: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!validName(name) || onlyLibrary(currentSources())) return null;
  let body: unknown;
  try {
    body = await request(`/api/music/library/artist-link?${new URLSearchParams({ name })}`, { method: "GET", signal }, fetcher);
  } catch (error) {
    // Bad input (400) or an unavailable catalog (503) simply means "no link".
    if (signal?.aborted) throw error;
    return null;
  }
  const result = z.object({ browseId: z.string().regex(artistIdPattern).nullable() }).safeParse(body);
  return result.success ? result.data.browseId : null;
}

/** Resolves a library album to its album page, or null when no exact match exists. */
export async function loadLibraryAlbumLink(artist: string, album: string, signal?: AbortSignal, fetcher: typeof fetch = fetch) {
  if (!validName(artist) || !validName(album) || onlyLibrary(currentSources())) return null;
  let body: unknown;
  try {
    body = await request(`/api/music/library/album-link?${new URLSearchParams({ artist, album })}`, { method: "GET", signal }, fetcher);
  } catch (error) {
    // Bad input (400) or an unavailable catalog (503) simply means "no link".
    if (signal?.aborted) throw error;
    return null;
  }
  const result = z.object({ browseId: z.string().regex(albumIdPattern).nullable() }).safeParse(body);
  return result.success ? result.data.browseId : null;
}
