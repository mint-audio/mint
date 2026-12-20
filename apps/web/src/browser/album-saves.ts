import { notifyBrowserActions } from "@/lib/browser-actions";
import { pluginPicture } from "@mint/client/picture";
import { currentSources } from "@mint/client/plugins";
import { safeThumbnailUrl } from "./catalog-api";

export type SavedAlbum = { id: string; title: string; artist: string; artworkUrl: string | null; savedAt: string };

const request = (path: string, init: RequestInit = {}) =>
  fetch(`/api/music/albums${path}`, { credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error", ...init });

/** The listener's saved albums, loaded once and updated optimistically. */
class AlbumStore {
  private albums = new Map<string, SavedAlbum>();
  private loading: Promise<void> | null = null;

  load() {
    this.loading ??= request("")
      .then((response) => response.ok ? response.json() as Promise<{ albums?: SavedAlbum[] }> : null)
      .then((body) => {
        if (!body?.albums) { this.loading = null; return; }
        for (const album of body.albums) this.albums.set(album.id, album);
        notifyBrowserActions();
        void this.fillCovers();
      })
      .catch(() => { this.loading = null; });
    return this.loading;
  }

  private covering = new Set<string>();

  /** Older saves have no cover: find one in the catalog once, show it, and keep it. */
  async fillCovers() {
    if (!currentSources().catalog) return;
    for (const album of this.albums.values()) {
      if (album.artworkUrl || this.covering.has(album.id)) continue;
      this.covering.add(album.id);
      try {
        const q = encodeURIComponent(`${album.artist} ${album.title}`);
        const response = await fetch(`/api/music/catalog/search?q=${q}&source=ytmusic&kind=album`, { credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error" });
        const body = response.ok ? await response.json() as { results?: { title?: string; thumbnail_url?: unknown }[] } : null;
        const wanted = album.title.toLowerCase();
        const hit = body?.results?.find((row) => row.title?.toLowerCase() === wanted && safeThumbnailUrl(row.thumbnail_url));
        const artworkUrl = hit && safeThumbnailUrl(hit.thumbnail_url);
        if (!artworkUrl || !this.albums.has(album.id)) continue;
        this.albums.set(album.id, { ...album, artworkUrl });
        notifyBrowserActions();
        await request(`/${encodeURIComponent(album.id)}`, {
          method: "PUT", headers: { "content-type": "application/json" },
          body: JSON.stringify({ title: album.title, artist: album.artist, artworkUrl }),
        });
      } catch { /* retried on the next page load */ }
    }
  }

  has(id: string) { return this.albums.has(id); }
  list() { return [...this.albums.values()]; }

  async toggle(album: { id: string; title: string; artist: string; artworkUrl?: string | null }) {
    const previous = this.albums.get(album.id);
    if (previous) this.albums.delete(album.id);
    else this.albums.set(album.id, { id: album.id, title: album.title, artist: album.artist, artworkUrl: album.artworkUrl ?? null, savedAt: new Date().toISOString() });
    notifyBrowserActions();
    try {
      const response = await request(`/${encodeURIComponent(album.id)}`, previous ? { method: "DELETE" } : {
        method: "PUT", headers: { "content-type": "application/json" },
        body: JSON.stringify({ title: album.title, artist: album.artist, ...((album.artworkUrl?.startsWith("https://") || pluginPicture(album.artworkUrl ?? "")) ? { artworkUrl: album.artworkUrl } : {}) }),
      });
      if (!response.ok) throw new Error("save failed");
    } catch {
      if (previous) this.albums.set(album.id, previous);
      else this.albums.delete(album.id);
      notifyBrowserActions();
      throw new Error(previous ? `Couldn’t remove ${album.title}.` : `Couldn’t save ${album.title}.`);
    }
    return !previous;
  }
}

export const albumStore = new AlbumStore();
