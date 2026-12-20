import type { PlaylistRole, PlaylistShare } from "@mint/client/playlists";
import { libraryLinks } from "@mint/client/playback";
import type { SmartRules } from "@mint/client/smart-playlists";
import type { Client, Track } from "../../types";
import { savedAnswer } from "../../hooks/useRequest.ts";
import { appendSongs } from "@mint/client/library";

export const music = "/api/music";

export const playlists = `${music}/collections`;

export const playlistPath = (id: string) => `${playlists}/${encodeURIComponent(id)}`;

export type Playlist = {
  ownerId: string; /** It shows on its owner's page; missing from an older server. */ onProfile?: boolean;
  id: string; title: string; description: string; artworkUrl: string | null; artworkUrls?: string[];
  rules: SmartRules | null; role: PlaylistRole; revision: number;
};

export type Summary = Playlist & { pinned: boolean; folderId: string | null; updatedAt: string };

export type Folder = { id: string; title: string };

export type Collections = {
  collections: Summary[]; folders: Folder[]; invitations: (Folder & { owner: string })[];
  /** Missing from an older server. */ pins?: { kind: string; id: string }[];
};

export type Artist = { id: string; name: string; thumbnailUrl: string | null; followedAt?: string };

export type Member = { userId: string; name: string; /** Missing from an older server, where everyone can. */ canEdit?: boolean };

export type Detail = Playlist & {
  entryTotal: number; durationTotal: number; ownerName: string; /** False when it was only opened from its owner's page; missing from an older server. */ saved?: boolean;
  /** Missing unless it is in your library. */ pinned?: boolean; folderId?: string | null;
  members: Member[]; collaborators: (Member & { accepted: boolean })[];
  /** Only for the owner of a fixed playlist; missing from an older server. */ share?: PlaylistShare;
};

export type Song = {
  id: string; title: string; artist: string; album: string | null;
  durationSec: number | null; artworkUrl: string; stage: string; explicit?: boolean;
};

export type Play = { id: string; createdAt: string; listenedMs: number };

export type Row = { key: string; track: Track; event?: Play; playable: boolean;
  /** In the history: its day, its time, and every play in a row of repeats. */ day?: string; note?: string; ids?: string[] };

export type Page = { rows: Row[]; next: number | null; total?: number; detail?: Detail; /** What it was loaded from. */ path?: string; /** From last time; the newest is on its way. */ saved?: boolean };

export function row(song: Song, key = song.id, event?: Play): Row {
  const { id, artist, title, album, durationSec, artworkUrl, stage, explicit } = song;
  return {
    key, event, playable: stage === "ready" || stage === "analyzing",
    track: { id, artist, title, album: album ?? undefined, thumb: artworkUrl,
      duration: durationSec == null ? undefined : durationSec * 1000, explicit, ...libraryLinks(artist, album) },
  };
}

const pageUrl = (path: string, page: number) => `${path}${path.includes("?") ? "&" : "?"}page=${page}`;

function readPage(path: string, page: number, body: unknown): Page {
  if (path === `${music}/history`) {
    const { entries } = body as { entries: { track: Song; event: Play }[] };
    // History returns a 101st lookahead row, unlike likes and playlists.
    return { rows: entries.slice(0, 100).map(({ track, event }) => row(track, event.id, event)),
      next: entries.length > 100 && page < 10000 ? page + 1 : null };
  }
  if (path.startsWith(`${playlists}/`)) {
    const { entries, hasMore, ...detail } = body as Detail & { entries: { entryId: string; track: Song }[]; hasMore: boolean };
    return { rows: entries.map(({ track, entryId }) => row(track, entryId)),
      total: detail.entryTotal, next: hasMore ? page + 1 : null, detail };
  }
  const data = body as { tracks: Song[]; nextPage: number | null; total?: number };
  return { rows: data.tracks.map(track => row(track)), next: data.nextPage, total: data.total };
}

export const loadPage = async (client: Client, path: string, page: number) => readPage(path, page, await client.request(pageUrl(path, page)));

/** The start of the list as it was last time, shown while the newest loads. */
export function savedPage(client: Client, path: string): Page | undefined {
  const body = savedAnswer(client, path && pageUrl(path, 0));
  return body ? { ...readPage(path, 0, body), path, saved: true } : undefined;
}

/** Pages `first` to `last`, or to the end. Once the total is known, a few load at a time. */
export async function loadPages(client: Client, path: string, first = 0, last = Infinity, stale = () => false): Promise<Page[]> {
  const pages: Page[] = [];
  let n = first, size = 1;
  while (true) {
    const batch = await Promise.all(Array.from({ length: size }, (_, i) => loadPage(client, path, n + i)));
    for (const page of batch) {
      pages.push(page);
      if (page.next === null || n >= last || stale()) return pages;
      if (page.next !== n + 1 || page.next > 10000) throw new Error("Invalid music page.");
      n = page.next;
    }
    const { total, rows } = pages[0];
    const left = total === undefined ? 1 : Math.ceil(total / (rows.length || 1)) - n;
    size = Math.max(1, Math.min(4, left, last - n + 1));
  }
}

export function mergePages(pages: Page[]): Page {
  const last = pages[pages.length - 1];
  const rows: Row[] = [];
  const seen = new Set<string>();
  for (const page of pages) {
    if (page.detail?.revision !== last.detail?.revision) {
      throw new Error("Playlist changed. Pull down to refresh.");
    }
    for (const item of page.rows) {
      if (!seen.has(item.key)) rows.push(item);
      seen.add(item.key);
    }
  }
  return { ...last, rows };
}

/** Adds songs to the end of a playlist. */
export function addSongs(client: Client, id: string, trackIds: string[]) {
  const path = playlistPath(id);
  return appendSongs(trackIds, {
    revision: async () => (await client.request<Playlist>(`${path}?page=0`)).revision,
    append: (revision, trackIds) => client.request(path, "PATCH", { action: "append", revision, trackIds }),
    changed: error => (error as { status?: number }).status === 409,
  });
}
