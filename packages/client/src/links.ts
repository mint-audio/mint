/** The web address of everything that can be shared, and what such an address opens. Both apps make and read the same links. A playlist has its own: `playlists.ts`. */
const part = encodeURIComponent;
/** The start of a text, for a search, never ending in half a character. */
const short = (text: string) => text.slice(0, 100).replace(/[\ud800-\udbff]$/, "");
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export const albumPath = (id: string) => /^(MPRE|OLAK)/.test(id) ? `/app/album/${part(id)}` : `/app/library/albums/${part(id)}?type=track`;
export const artistPath = (id: string) => /^(MPLA)?UC/.test(id) ? `/app/artist/${part(id)}` : `/app/library/artists/${part(id)}?type=album`;
export const stationLink = (id: string) => `/app/stations/${part(id)}`;
/** A page of a plugin, such as one plant of a garden. */
export const pluginPath = (id: string, page: string, item?: string) => `/app/plugin/${part(id)}/${part(page)}${item ? `/${part(item)}` : ""}`;

/** One song. A song that isn't in Mint opens its catalog album, or a search when the album isn't known. */
export function songPath(song: { id?: string; videoId?: string | null; title: string; artist?: string; /** Its catalog album. */ albumId?: string | null }) {
  if (song.videoId && song.albumId && /^MPRE/.test(song.albumId)) return `${albumPath(song.albumId)}?song=${part(song.videoId)}`;
  if (song.id && uuid.test(song.id)) return `/app/song/${song.id}`;
  return `/app/search?q=${part(short([song.title, song.artist].filter(Boolean).join(" ")))}`;
}

/** The library page a `/app/song/…` link leads to: the song's album. Songs without an album are found by title among that artist's others. */
export const songAlbumPath = (song: { id: string; title: string; album?: string; albumId: string }) =>
  `${albumPath(song.albumId)}${song.album ? "" : `&q=${part(short(song.title))}`}&song=${part(song.id)}`;

/** Everybody here. */
export const peoplePath = "/app/people";
/** A member's own page, or who they follow or are followed by. */
export const memberPath = (id: string, around?: "followers" | "following") => `/app/people/${part(id)}${around ? `/${around}` : ""}`;

export type LinkTarget = { host: string; kind: "song" | "album" | "artist" | "playlist" | "station" | "blend" | "jam" | "blendInvite" | "sharedPlaylist" | "search" | "plugin" | "member"; id: string; /** Of a plugin or member: which of its pages, and what that shows. */ page?: string; item?: string; /** The song to point out in an album. */ song?: string };

const pages: [RegExp, LinkTarget["kind"]][] = [
  [/^song\/([0-9a-f-]{36})$/i, "song"], [/^(?:library\/albums|album)\/([^/]+)$/, "album"], [/^(?:library\/artists|artist)\/([^/]+)$/, "artist"],
  [/^collection\/(?!new$)([^/]+)$/, "playlist"], [/^stations\/([^/]+)$/, "station"], [/^blends\/([^/]+)$/, "blend"],
  [/^jam\/([a-z0-9-]+)$/i, "jam"], [/^blend\/([a-z0-9-]+)$/i, "blendInvite"], [/^playlist\/([a-z0-9]{12})$/i, "sharedPlaylist"],
];

/** Reads a Mint link, as `https://` or as `mint://`; null when the phone app has no page for it. */
export function linkTarget(link: string): LinkTarget | null {
  const match = /^(?:https?|mint):\/\/([^/?#]+)\/app\/([^?#]*)(?:\?([^#]*))?/i.exec(link);
  if (!match) return null;
  const host = match[1]!.toLowerCase(), path = match[2]!.replace(/\/+$/, "");
  const query = (name: string) => new RegExp(`(?:^|&)${name}=([^&]*)`).exec(match[3] ?? "")?.[1]?.replace(/\+/g, " ");
  try {
    if (path === "search") {
      const id = decodeURIComponent(query("q") ?? "").trim();
      return id ? { host, kind: "search", id } : null;
    }
    const plugin = /^plugin\/([a-z0-9_-]{1,40})\/([a-z0-9_-]{1,40})(?:\/([A-Za-z0-9_-]{1,100}))?$/.exec(path);
    if (plugin) return { host, kind: "plugin", id: plugin[1]!, page: plugin[2]!, ...(plugin[3] ? { item: plugin[3] } : {}) };
    const member = /^people\/([0-9a-f-]{36})(?:\/(followers|following))?$/i.exec(path);
    if (member) return { host, kind: "member", id: member[1]!.toLowerCase(), ...(member[2] ? { page: member[2] } : {}) };
    for (const [pattern, kind] of pages) {
      const found = pattern.exec(path)?.[1];
      if (!found) continue;
      const song = kind === "album" && query("song");
      const id = decodeURIComponent(found);
      return { host, kind, id: kind === "jam" || kind === "blendInvite" || kind === "sharedPlaylist" ? id.replace(/-/g, "").toUpperCase() : id, ...(song ? { song: decodeURIComponent(song) } : {}) };
    }
  } catch { /* A broken escape opens nothing. */ }
  return null;
}

/** The same page in the phone app. */
export const appLink = (url: string) => url.replace(/^https?:/i, "mint:");
