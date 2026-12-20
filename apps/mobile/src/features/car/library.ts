// What the car screen lists and plays: four tabs, the songs in them, and the playing queue.
// plugins/car/MintCarService.kt draws it. Only songs ready to play are listed; browsing never adds music.
import { stationLine, stationPath, stationsPath, type Station, type StationDetail } from "../../../../../packages/client/src/stations.ts";
import { coverUrls } from "../../../../../packages/client/src/library.ts";
import { loadPages, mergePages, music, playlistPath, playlists, type Collections } from "../library/data.ts";
import type { Client, Track } from "../../types";
import type { State } from "../player/engine";

export type CarRow = { id: string; title: string; subtitle?: string; art?: string; folder?: boolean };

const SHUFFLE = "*shuffle";
const ready = (stage?: string) => stage === "ready" || stage === "analyzing";
const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();

const collections = async (client: Client) => (await client.request<Collections>(playlists)).collections
  .sort((a, b) => Number(b.pinned) - Number(a.pinned));

/** The songs of one list, in order. A screen shows its first page; playing it goes further, if the connection allows. */
export async function carSongs(client: Client, list: string, last = 9): Promise<Track[]> {
  if (list === "downloads") return client.read<Track[]>("downloads") ?? [];
  if (list.startsWith("station:")) {
    const { songs } = await client.request<StationDetail>(stationPath(list.slice(8)));
    return songs.flatMap(({ library, title, artist, album, artworkUrl, durationSec, explicit }) => library && ready(library.stage)
      ? [{ id: library.trackId, title, artist, album: album ?? undefined, thumb: artworkUrl ?? undefined, duration: (durationSec ?? 0) * 1000, explicit }] : []);
  }
  const path = list === "liked" ? `${music}/likes` : playlistPath(list.slice("playlist:".length));
  const load = async (last: number) => mergePages(await loadPages(client, path, 0, last));
  const page = await load(last).catch(() => load(0));
  return page.rows.filter(row => row.playable).map(row => row.track);
}

/** The rows on one screen. Songs carry their list, so a tap plays the rest of it too. */
export async function carRows(client: Client, list: string): Promise<CarRow[]> {
  if (list === "playlists") return (await collections(client)).map(item =>
    ({ id: `playlist:${item.id}`, title: item.title, art: client.url(coverUrls(item)[0]), folder: true }));
  if (list === "stations") {
    const { stations } = await client.request<{ stations: Station[] }>(stationsPath);
    // Charts and empty stations may have nothing to play without adding songs first.
    return stations.filter(station => station.total).sort((a, b) => Number(b.saved) - Number(a.saved)).map(station =>
      ({ id: `station:${station.id}`, title: station.title, subtitle: stationLine(station), art: client.url(station.cover.photo ?? station.artworkUrl) }));
  }
  const songs = await carSongs(client, list, 0);
  const rows: CarRow[] = songs.map((track, index) =>
    ({ id: `${list}/${index}/${track.id}`, title: track.title, subtitle: track.artist, art: client.url(track.thumb) }));
  return rows.length > 1 ? [{ id: `${list}/${SHUFFLE}`, title: "Shuffle" }, ...rows] : rows;
}

/** What a tapped row plays. The list may have changed since it was shown, so the song is found again. */
export async function carChoice(client: Client, id: string): Promise<{ tracks: Track[]; index: number; shuffle: boolean }> {
  const [list, place, song] = id.split("/");
  const tracks = await carSongs(client, list);
  // A station or Shuffle: the whole list.
  if (!song) return { tracks, index: 0, shuffle: place === SHUFFLE };
  const index = tracks[Number(place)]?.id === song ? Number(place) : tracks.findIndex(track => track.id === song);
  // A song that has left its list must not start a different one.
  return index < 0 ? { tracks: [], index: 0, shuffle: false } : { tracks, index, shuffle: false };
}

/** "Play … on Mint": a list with that name, otherwise the best matching songs in the library. */
export async function carSearch(client: Client, query: string): Promise<Track[]> {
  if (same(query, "Liked Songs")) return carSongs(client, "liked");
  const name = query.replace(/\s+playlist$/i, "");
  const list = await collections(client).then(all => all.find(item => same(item.title, query) || same(item.title, name)), () => undefined);
  if (list) return carSongs(client, `playlist:${list.id}`);
  const { items } = await client.request<{ items: Track[] }>(
    `/api/player/catalog?kind=library&q=${encodeURIComponent(query)}&type=track&size=50`);
  return items;
}

export type CarState = {
  index: number; playing: boolean; loading: boolean; position: number; speed: number;
  queue: { uid: string; title: string; artist: string; album?: string; art: string; duration: number }[];
};

/** The player as the car sees it: the last song, this one and the next few. */
export function carState(state: State, art: (path?: string) => string): CarState {
  const first = Math.max(0, state.index - 1);
  return {
    index: state.index - first, playing: state.playing, loading: state.loading, position: state.position, speed: state.speed,
    queue: state.queue.slice(first, state.index + 30).map((track, i) => ({
      uid: `${first + i}:${track.id}`, title: track.title, artist: track.artist, album: track.album || undefined, art: art(track.thumb),
      duration: first + i === state.index && state.duration ? state.duration : (track.duration ?? 0) / 1000,
    })),
  };
}

/** Where in the queue a row from carState is now, or -1 when the queue has changed. */
export function carPlace(state: State, uid: string) {
  const [place, id] = uid.split(":");
  return state.queue[Number(place)]?.id === id ? Number(place) : state.queue.findIndex(track => track.id === id);
}

/** True when the car's own clock no longer tells the truth. Steady playback needs no updates. */
export function carMoved(last: { state: State; at: number } | undefined, next: State, now: number) {
  if (!last) return true;
  const { state, at } = last;
  if (state.queue !== next.queue || state.index !== next.index || state.playing !== next.playing ||
      state.loading !== next.loading || state.speed !== next.speed || state.duration !== next.duration) return true;
  const expected = state.position + (state.playing && !state.loading ? (now - at) / 1000 * state.speed : 0);
  return Math.abs(next.position - expected) > 2;
}
