import { notifyBrowserActions } from "@/lib/browser-actions";

export type FollowedArtist = { id: string; name: string; thumbnailUrl: string | null; /** All of their music is being added, not only new releases. */ everything?: boolean; followedAt?: string };

const sameOrigin = { credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error" } as const;
const path = (id: string) => `/api/music/artist-follows/${encodeURIComponent(id)}`;
const put = ({ id, name, thumbnailUrl, everything }: { id: string; name: string; thumbnailUrl?: string | null; everything?: boolean }) =>
  fetch(path(id), { method: "PUT", ...sameOrigin, headers: { "content-type": "application/json" },
    body: JSON.stringify({ name, everything, ...(thumbnailUrl?.startsWith("https://") ? { thumbnailUrl } : {}) }) });

/** The listener's followed artists, loaded once and updated optimistically. */
class FollowStore {
  private artists = new Map<string, FollowedArtist>();
  private loading: Promise<void> | null = null;

  load() {
    this.loading ??= fetch("/api/music/artist-follows", sameOrigin)
      .then((response) => response.ok ? response.json() as Promise<{ artists?: FollowedArtist[] }> : null)
      .then((body) => {
        if (!body?.artists) { this.loading = null; return; }
        for (const artist of body.artists) this.artists.set(artist.id, artist);
        notifyBrowserActions();
      })
      .catch(() => { this.loading = null; });
    return this.loading;
  }

  get(id: string) { return this.artists.get(id); }
  has(id: string) { return this.artists.has(id); }
  list() { return [...this.artists.values()]; }

  /** Also adds everything a followed artist has already released. The server keeps going on its own. */
  async addEverything(id: string) {
    const artist = this.artists.get(id);
    if (!artist || artist.everything) return;
    const mark = (everything: boolean) => { if (this.artists.has(id)) this.artists.set(id, { ...artist, everything }); notifyBrowserActions(); };
    mark(true);
    const response = await put({ ...artist, everything: true }).catch(() => null);
    if (response?.ok) return;
    mark(false);
    throw new Error(`Couldn’t add everything by ${artist.name}. Try again.`);
  }

  async toggle(artist: { id: string; name: string; thumbnailUrl?: string | null }) {
    const previous = this.artists.get(artist.id), wasFollowing = !!previous;
    if (wasFollowing) this.artists.delete(artist.id);
    else this.artists.set(artist.id, { id: artist.id, name: artist.name, thumbnailUrl: artist.thumbnailUrl ?? null, followedAt: new Date().toISOString() });
    notifyBrowserActions();
    try {
      const response = wasFollowing ? await fetch(path(artist.id), { method: "DELETE", ...sameOrigin }) : await put(artist);
      if (!response.ok) throw new Error("follow failed");
    } catch {
      if (previous) this.artists.set(artist.id, previous);
      else this.artists.delete(artist.id);
      notifyBrowserActions();
      throw new Error(wasFollowing ? `Couldn’t unfollow ${artist.name}.` : `Couldn’t follow ${artist.name}.`);
    }
    return !wasFollowing;
  }
}

export const followStore = new FollowStore();
