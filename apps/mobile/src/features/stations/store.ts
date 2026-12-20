// Every station and which ones are saved, shared by Home, the hub, the station page and the library.
import { libraryLinks } from "@mint/client/playback";
import { useEffect, useMemo, useSyncExternalStore } from "react";
import { openedStation, stationContext, stationPath, stationsHere, stationsPath, type Station, type StationSong } from "@mint/client/stations";
import { keep } from "../../hooks/useRequest";
import type { Client } from "../../types";
import { useSources } from "../sources";
import type { Song } from "../discover/data";

type Listing = { stations: Station[] };
let owner: Client | undefined, stations: Station[] | undefined, loading: Promise<void> | undefined, failed = false;
const listeners = new Set<() => void>();
const publish = (next: Station[] | undefined) => { stations = next; listeners.forEach(listener => listener()); };
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };

export function loadStations(client: Client) {
  if (owner !== client) {
    owner = client; loading = undefined;
    // The last listing shows at once, and keeps showing offline.
    publish(client.read<Listing>(`get:${stationsPath}`)?.stations);
  }
  loading ??= client.request<Listing>(stationsPath).then(page => { failed = false; if (owner === client) publish(keep(page.stations)(stations)); },
    () => { failed = true; publish(stations && [...stations]); }).finally(() => { loading = undefined; });
  return loading;
}

export function useStations(client: Client) {
  const all = useSyncExternalStore(subscribe, () => owner === client ? stations : undefined);
  useEffect(() => { void loadStations(client); }, [client]);
  const { catalog } = useSources(), list = useMemo(() => all && stationsHere(all, catalog), [all, catalog]);
  return { stations: list, failed: failed && !list, retry: () => void loadStations(client) };
}

/** Moves a station to the front of Home's shelf, once the listing is in. */
export const stationOpened = (client: Client, id: string) =>
  void loadStations(client).then(() => { if (owner === client && stations) publish(openedStation(stations, id)); });

/** Newest save first. */
export const savedStations = (list?: Station[]) => (list ?? []).filter(station => station.saved)
  .sort((a, b) => (b.savedAt ?? "").localeCompare(a.savedAt ?? ""));

export async function toggleStation(client: Client, id: string) {
  const saved = !stations?.find(station => station.id === id)?.saved;
  const mark = (value: boolean) => publish(stations?.map(station => station.id === id
    ? { ...station, saved: value, savedAt: value ? new Date().toISOString() : null } : station));
  mark(saved);
  try { await client.request(`${stationPath(id)}/save`, saved ? "PUT" : "DELETE"); }
  catch (error) { mark(!saved); throw error; }
  return saved;
}

export function stationSong(song: StationSong): Song {
  return {
    title: song.title, artist: song.artist, album: song.album ?? undefined, thumb: song.artworkUrl ?? undefined,
    duration: (song.durationSec ?? 0) * 1000, explicit: song.explicit, listed: song.library, videoId: song.videoId,
    ...(song.library ? libraryLinks(song.artist, song.album) : {}),
    context: song.videoId && (song.importable || song.library) ? stationContext(song) : undefined,
  };
}
