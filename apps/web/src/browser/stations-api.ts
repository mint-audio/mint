import { openedStation, stationPath, stationsPath, type Station, type StationDetail, type StationSong } from "@mint/client/stations";
import { notifyBrowserActions } from "@/lib/browser-actions";
import { safeThumbnailUrl } from "./catalog-api";
import type { SongRowSong } from "./song-row";

async function request<T>(path: string, method = "GET"): Promise<T> {
  const response = await fetch(path, { method, credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error" });
  const body = await response.json().catch(() => null) as { error?: string } | null;
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok || !body) throw new Error(body?.error ?? "Stations couldn’t load.");
  return body as T;
}

export const loadStation = (id: string) => request<StationDetail>(stationPath(id));
export { stationLink as stationHref } from "@mint/client/links";

/** The shared catalog row for one station song. */
export function stationRow(song: StationSong): SongRowSong {
  return { videoId: song.videoId, title: song.title, importable: song.importable && !!song.videoId, library: song.library, artist: song.artist, album: song.album,
    thumbnail_url: safeThumbnailUrl(song.artworkUrl), duration_seconds: song.durationSec, artistIds: song.artistIds, explicit: song.explicit };
}

/** Every station plus which ones this listener saved; loaded once and updated optimistically. */
class StationStore {
  private stations: Station[] | null = null;
  private loading: Promise<void> | null = null;
  error = "";

  load(again = false) {
    if (again) this.loading = null;
    this.loading ??= request<{ stations: Station[] }>(stationsPath).then(({ stations }) => { this.stations = stations; this.error = ""; })
      .catch((failure: unknown) => { this.loading = null; this.error = failure instanceof Error ? failure.message : "Stations couldn’t load."; })
      .finally(notifyBrowserActions);
    return this.loading;
  }

  list() { return this.stations; }
  /** Newest save first. */
  saved() {
    return (this.stations ?? []).filter((station) => station.saved).sort((a, b) => (b.savedAt ?? "").localeCompare(a.savedAt ?? ""));
  }
  has(id: string) { return !!this.stations?.find((station) => station.id === id)?.saved; }

  opened(id: string) {
    if (!this.stations) return;
    this.stations = openedStation(this.stations, id);
    notifyBrowserActions();
  }

  private mark(id: string, saved: boolean) {
    this.stations = (this.stations ?? []).map((station) => station.id === id ? { ...station, saved, savedAt: saved ? new Date().toISOString() : null } : station);
    notifyBrowserActions();
  }

  async toggle(id: string) {
    const saved = this.has(id);
    this.mark(id, !saved);
    try { await request(`${stationPath(id)}/save`, saved ? "DELETE" : "PUT"); }
    catch (failure) { this.mark(id, saved); throw failure; }
    return !saved;
  }
}

export const stationStore = new StationStore();
