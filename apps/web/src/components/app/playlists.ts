import { appendSongs } from "@mint/client/library";
import { canEditPlaylist } from "@mint/client/playlists";
import type { SmartRules } from "@mint/client/smart-playlists";
import { musicRequest, type CollectionList } from "@/lib/music-client";

type Request = <T>(path: string, method?: string, data?: unknown) => Promise<T>;
export type PlaylistSummary = CollectionList["collections"][number];
type Detail = { id: string; title: string; revision: number; entries: { entryId: string; track: { id: string } }[] };

const defaultRequest: Request = (path, method, data) => musicRequest(path, method, data);

/** Spotify-style default name: one past the highest existing "My Playlist #n". */
export function nextPlaylistTitle(titles: readonly string[]) {
  let highest = 0;
  for (const title of titles) {
    const match = /^My Playlist #(\d+)$/i.exec(title.trim());
    if (match) highest = Math.max(highest, Number(match[1]));
  }
  return `My Playlist #${highest + 1}`;
}

/** Fixed playlists the member can add songs to, most recently changed first. */
export function editablePlaylists(list: CollectionList | null | undefined) {
  return (list?.collections ?? []).filter((playlist) => playlist.rules === null && canEditPlaylist(playlist))
    .sort((a, b) => new Date(b.updatedAt).getTime() - new Date(a.updatedAt).getTime());
}

export async function listPlaylists(request: Request = defaultRequest) {
  return request<CollectionList>("collections");
}

export async function createPlaylist(title: string, request: Request = defaultRequest, rules?: SmartRules) {
  const created = await request<{ id: string; title?: string; revision?: number }>("collections", "POST", { title: title.trim().slice(0, 200), ...(rules && { rules }) });
  return { id: created.id, title: created.title ?? title };
}

export async function playlistTrackIds(id: string, request: Request = defaultRequest) {
  const detail = await request<Detail>(`collections/${encodeURIComponent(id)}`);
  return new Set(detail.entries.map((entry) => entry.track.id));
}

/** Adds songs to the end of a playlist. Returns the IDs that were appended. */
export async function addToPlaylist(id: string, trackIds: string[], request: Request = defaultRequest) {
  const unique = [...new Set(trackIds)], path = `collections/${encodeURIComponent(id)}`;
  await appendSongs(unique, {
    revision: async () => (await request<Detail>(`${path}?page=0`)).revision,
    append: (revision, trackIds) => request(path, "PATCH", { action: "append", revision, trackIds }),
    changed: (error) => error instanceof Error && /changed in another session/i.test(error.message),
  });
  return unique;
}
