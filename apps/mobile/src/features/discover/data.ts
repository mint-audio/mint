import { blocked, type Blocks } from "@mint/client/taste";
import { shuffleSongs, spreadShuffled } from "../../../../../packages/client/src/queue.ts";
import type { Origin } from "@mint/client/plugins";
import type { Also } from "@mint/client/plugin-links";
import type { Client, Track } from "../../types";

export type Context = { query: string } | { artistId: string } | { albumId: string } | { chartId: string };

export type Status = { trackId: string; stage: string; progress?: number };

export type Song = Omit<Track, "id" | "videoId"> & {
  library?: Status | null;
  listed?: Status | null;
  videoId?: string | null;
  context?: Context;
};

export type Tile = {
  kind: "liked" | "album" | "artist" | "playlist" | "ytAlbum" | "ytArtist";
  id: string; title: string; subtitle?: string | null; imageUrl?: string | null; /** Four albums, for a playlist. */ artworkUrls?: string[];
  /** Other sources that have an album. */ also?: Also[];
};

export type HomeSong = {
  title: string; artist: string; album?: string | null; imageUrl?: string | null;
  trackId?: string | null; videoId?: string | null; importable: boolean;
  libraryArtistId?: string; libraryAlbumId?: string; durationMs?: number; explicit?: boolean;
  library?: Status | null; context: Context; origin?: Origin | null; also?: Also[];
};

export type Shelf = { id: string; title: string; subtitle?: string | null } &
  ({ kind: "cards" | "artists"; items: Tile[] } | { kind: "songs"; items: HomeSong[] });

export type HomeData = { quickPicks: Tile[]; mixes?: string[]; shelves: Shelf[] };

export type LocalPage = { title?: string; items: Track[]; total: number; start: number };

export type Item = {
  title: string; provider_id: string; key?: string; kind?: string; artist?: string | null; album?: string | null;
  artist_ids?: string[]; thumbnail_url?: string | null; video_id?: string | null;
  duration_seconds?: number | null; music_video_type?: string | null;
  importable?: boolean | null; library?: Status | null; year?: string | null; album_type?: string | null; explicit?: boolean;
  origin?: Origin | null; /** Other sources that have it. */ also?: Also[];
};

export type Artist = { name: string; thumbnail_url?: string; items: Item[]; description?: string | null; origin?: Origin | null };

export type Releases = { items: Item[]; complete: boolean };

export type Album = {
  title: string; artist?: string; artist_ids?: string[]; thumbnail_url?: string;
  year?: string; album_type?: string | null; tracks: Item[]; complete: boolean; description?: string | null; origin?: Origin | null; also?: Also[];
  /** For a folder of a plugin linked to this album: its files that aren't on the album. */
  folder?: Item[];
};

export type CatalogResults = { results: Item[]; corrected?: string; /** Asks for the results after these. */ next?: string };

export type SongPage = { name: string; songs: Item[]; complete: boolean };

export type Mix = { explanation: string; items: { item: Track; reason: string }[] };

export type Follow = { id: string; name: string; thumbnailUrl?: string | null; everything?: boolean };

export const catalog = "/api/music/catalog/ytmusic";

export const follows = "/api/music/artist-follows";

export const cobalt = "/api/music/acquisition/cobalt";

export const encode = encodeURIComponent;

/** Catalog albums; every other album ID is one in the library. */
export const catalogAlbumId = /^MPRE[A-Za-z0-9_-]{1,60}$/;

export const localAlbumPath = (id: string) => `/api/player/catalog?kind=album&id=${encode(id)}&size=500&type=track`;

/** `mixed` is one lookup for the best artists and albums. */
export function searchPath(query: string, kind: "song" | "artist" | "album" | "mixed", next?: string) {
  return `/api/music/catalog/search?q=${encode(query)}&source=ytmusic&kind=${kind}${next ? `&page=${encode(next)}` : ""}`;
}

export function homeSong(row: HomeSong): Song {
  return {
    title: row.title, artist: row.artist, album: row.album ?? undefined, thumb: row.imageUrl ?? undefined,
    artistId: row.libraryArtistId, albumId: row.libraryAlbumId, duration: row.durationMs, explicit: row.explicit, origin: row.origin, also: row.also,
    library: row.videoId ? null : row.library ?? (row.trackId ? { trackId: row.trackId, stage: "ready" } : null),
    listed: row.videoId ? row.library : null,
    videoId: row.videoId, context: row.videoId && (row.importable || row.library) ? row.context : undefined,
  };
}

export function providerSong(row: Item, context: Context, album?: Album): Song {
  // Search uses provider_id, while chart, artist and album listings use video_id.
  const videoId = "query" in context ? row.provider_id : row.video_id;
  const seconds = row.duration_seconds ?? 0;
  const eligible = row.importable ?? (!album &&
    ["MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_OMV"].includes(row.music_video_type ?? "") &&
    Number.isInteger(seconds) && seconds >= 1 && seconds <= 3600 &&
    !!row.artist_ids?.length && row.artist_ids.every(id => /^(?:MPLA)?UC[A-Za-z0-9_-]{22}$/.test(id)));
  return {
    title: row.title, artist: row.artist || album?.artist || "", album: row.album ?? album?.title,
    thumb: row.thumbnail_url ?? album?.thumbnail_url, duration: seconds * 1000, explicit: row.explicit, origin: row.origin ?? album?.origin, also: row.also,
    artistId: row.artist_ids?.find(id => /^(?:MPLA)?UC[A-Za-z0-9_-]{1,124}$/.test(id)),
    artistIds: row.artist_ids?.every(id => /^(?:MPLA)?UC[A-Za-z0-9_-]{1,124}$/.test(id)) ? row.artist_ids : undefined,
    listed: row.library, videoId,
    context: (eligible || row.library) && videoId && /^[A-Za-z0-9_-]{11}$/.test(videoId) ? context : undefined,
  };
}

export function providerTiles(items: Item[], kind: "artist" | "album"): Tile[] {
  const valid = kind === "artist" ? /^(?:MPLA)?UC[A-Za-z0-9_-]{1,124}$/ : /^MPRE[A-Za-z0-9_-]{1,60}$/;
  return items.filter(row => (!row.kind || row.kind === kind) && valid.test(row.provider_id)).map(row => ({
    kind, id: row.provider_id,
    title: row.title, imageUrl: row.thumbnail_url,
    subtitle: kind === "artist" ? "Artist" : [row.artist, row.year].filter(Boolean).join(" · "), also: row.also,
  }));
}

/** A plugin's playlists, which open like albums. */
export const playlistTiles = (items: Item[]): Tile[] => items.filter(row => row.kind === "playlist")
  .map(row => ({ kind: "playlist", id: row.provider_id, title: row.title, imageUrl: row.thumbnail_url, subtitle: row.origin?.from }));

export function localTiles(items: Track[], kind: "artist" | "album"): Tile[] {
  return items.map(row => ({
    kind, id: row.id, title: row.title || "Unknown album", imageUrl: row.thumb,
    subtitle: kind === "artist" ? "Artist" : row.artist,
  }));
}

export async function artistRadio(client: Client, id: string) {
  const blocks = client.read<Blocks>("get:/api/music/preferences") ?? {};
  const seed = await client.request<Artist>(`${catalog}/artist/${encode(id)}`);
  const related = spreadShuffled(providerTiles(seed.items, "artist").filter(tile => tile.id !== id && !blocked(blocks, { artist: tile.title })), () => "").slice(0, 3);
  const pages = await Promise.allSettled(related.map(tile => client.request<Artist>(`${catalog}/artist/${encode(tile.id)}`)));
  const pool = (artist: Artist, artistId: string) => shuffleSongs(artist.items.filter(row => row.kind === "song")
    .map(row => providerSong(row, { artistId })).filter(song => song.context && !blocked(blocks, { id: song.listed?.trackId })));
  const pools = [pool(seed, id)];
  pages.forEach((page, i) => {
    if (page.status === "fulfilled") pools.push(pool(page.value, related[i].id));
  });
  const seen = new Set<string>();
  const songs: Song[] = [];
  for (let i = 0; i < Math.max(...pools.map(group => group.length)); i++) {
    for (const group of pools) {
      const song = group[i];
      const key = song?.videoId || song?.library?.trackId;
      if (key && !seen.has(key)) {
        songs.push(song);
        seen.add(key);
      }
    }
  }
  return { songs, partial: pages.some(page => page.status === "rejected") };
}
