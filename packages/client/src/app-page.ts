/** Mint's side of a plugin's own page. What comes out of the frame is somebody else's code talking, so everything is read
 * and limited here before Mint does anything with it. `plugin-kit.ts` is the other side. */
import { itemId, raw, some, text, tidy, uuid, word } from "./feature-ui";
import type { AppDo, AppOpen, AppPlace, AppPlay, AppPlaying, AppSong, AppTap } from "./plugin-kit";

export * from "./plugin-kit";

const number = (value: unknown, from: number, to: number) => typeof value === "number" && Number.isFinite(value) ? Math.min(to, Math.max(from, value)) : undefined;
const line = (value: unknown, most: number) => typeof value === "string" ? value.slice(0, most) : undefined;

/** A path of the plugin's own program. Nothing in it leads anywhere else. */
export const callPath = (value: unknown) => typeof value === "string" && value.length <= 600 && /^[A-Za-z0-9_~.-]+(?:\/[A-Za-z0-9_~.-]+)*(?:\?[\x21\x24-\x7e]*)?$/.test(value)
  && !value.split("?")[0]!.split("/").some((part) => /^\.+$/.test(part)) ? value : undefined;
export const callAddress = (feature: string, path: string) => `/api/features/${encodeURIComponent(feature)}/call/${path}`;

export function appSong(value: unknown): AppSong | undefined {
  const song = raw(value), id = uuid(song.id), title = text(song.title, 300);
  return id && title ? tidy({ id, title, artist: line(song.artist, 300) ?? "", album: text(song.album, 300), art: song.art === true }) : undefined;
}
export function appPlace(value: unknown): AppPlace | undefined {
  const { page, item } = raw(value), at = word(page);
  return at && (item === undefined || item === null || itemId(item)) ? tidy({ page: at, item: itemId(item) }) : undefined;
}
export function appPlaying(value: unknown): AppPlaying | null {
  const now = raw(value), id = itemId(now.id), title = text(now.title, 200), place = appPlace(now), length = number(now.length, 0, 360_000);
  if (!id || !title || !place || !length) return null;
  const at = (from: unknown) => number(raw(from).at, 0, length) ?? 0;
  return tidy({
    id, title, ...place, length, at: number(now.at, 0, length) ?? 0, playing: now.playing === true, waiting: now.waiting === true || undefined, volume: number(now.volume, 0, 2), muted: now.muted === true,
    songs: some(now.songs, (item) => { const song = appSong(item); return song && tidy({ ...song, at: at(item), hue: number(raw(item).hue, -3600, 3600) }); }, 200),
    notes: some(now.notes, (item) => { const said = text(raw(item).text, 100); return said ? { at: at(item), text: said } : undefined; }, 1000),
    loud: some(now.loud, (item) => number(item, 0, 1), 4000), file: callPath(now.file),
  }) as AppPlaying;
}
export function appOpen(value: unknown): AppOpen | undefined {
  const { to, id, title } = raw(value);
  if (to === "home" || to === "search" || to === "library" || to === "liked") return { to };
  if (to === "playlist" || to === "song") { const at = uuid(id); return at ? tidy({ to, id: at, title: text(title, 200) }) : undefined; }
  if (to === "album" || to === "artist") return typeof id === "string" && /^[A-Za-z0-9_-]{1,2000}$/.test(id) ? tidy({ to, id, title: text(title, 200) }) : undefined;
  return undefined;
}
export function appPlay(value: unknown): AppPlay | undefined {
  const known = raw(value), song = appSong(known.song), flow = known.flow === true, list = raw(known.list), id = uuid(list.id);
  if (song) return { song };
  if (list.kind === "liked" || list.kind === "queue") return { list: { kind: list.kind }, flow };
  if (list.kind === "playlist" && id) return { list: { kind: "playlist", id }, flow };
  return undefined;
}

export type Asked =
  | { ask: "call"; path: string; method: "GET" | "POST" | "PUT" | "DELETE"; body?: unknown }
  | { ask: "media" } | { ask: "playlists" } | { ask: "songs"; words: string } | { ask: "words"; song: string } | { ask: "liked"; songs: string[] } | { ask: "like"; song: { id: string; title: string } }
  | { ask: "picture"; song?: string; name?: string; plain?: boolean } | { ask: "copy"; text: string }
  | { ask: "toast"; text: string; tone: "neutral" | "success" | "error"; button?: string } | { ask: "confirm"; title: string; text?: string; yes: string; danger: boolean };
/** A question that Mint answers; null for anything else. */
export function readAsked(name: unknown, what: unknown): Asked | null {
  const known = raw(what);
  switch (name) {
    case "media": case "playlists": return { ask: name };
    case "call": {
      const path = callPath(known.path), method = known.method;
      return path && (method === "GET" || method === "POST" || method === "PUT" || method === "DELETE") ? tidy({ ask: name, path, method, body: method === "GET" ? undefined : known.body ?? {} }) as Asked : null;
    }
    case "songs": { const words = line(what, 200); return words === undefined ? null : { ask: name, words }; }
    case "words": { const song = uuid(what); return song ? { ask: name, song } : null; }
    case "liked": return { ask: name, songs: some(what, uuid, 1000) };
    case "like": { const id = uuid(known.id), title = text(known.title, 300); return id && title ? { ask: name, song: { id, title } } : null; }
    case "picture": { const of = line(what, 2000) ?? "", plain = of.startsWith("plain:"), song = uuid(of.slice(plain ? 6 : 5)); return (plain || of.startsWith("song:")) && song ? { ask: name, song, plain } : of.startsWith("/") ? { ask: name, name: of } : null; }
    case "copy": { const copied = line(what, 200_000); return copied ? { ask: name, text: copied } : null; }
    case "toast": { const said = text(known.text, 300); return said ? tidy({ ask: name, text: said, tone: known.tone === "success" || known.tone === "error" ? known.tone : "neutral" as const, button: text(known.button, 40) }) as Asked : null; }
    case "confirm": { const title = text(known.title, 200); return title ? tidy({ ask: name, title, text: text(known.text, 600), yes: text(known.yes, 40) ?? "OK", danger: known.danger === true }) as Asked : null; }
    default: return null;
  }
}

export type Told =
  | { tell: "ready" | "touched" | "changed" } | { tell: "cover"; on: boolean } | { tell: "go"; place: AppPlace; replace: boolean } | { tell: "open"; open: AppOpen }
  | { tell: "menu"; song: AppSong; x: number; y: number } | { tell: "wash"; wash: { song: string } | { colors: [string, string, string] } | null } | { tell: "playing"; now: AppPlaying | null }
  | { tell: "play"; play: AppPlay } | { tell: "save"; path: string; name: string } | { tell: "keep"; name: string; value: string | null } | { tell: "assistant"; text: string }
  | { tell: "add"; title: string; songs: string[] } | { tell: "key"; key: KeyboardEventInit };
/** The keys of Mint's that work in a frame as well. */
const KEYS = /^(?: |Arrow(?:Left|Right|Up|Down)|Escape|[mslj/?k])$/i;
const COLOR = /^#[\da-f]{6}$/i;
/** Something the page says; null for anything Mint doesn't know. */
export function readTold(name: unknown, what: unknown): Told | null {
  const known = raw(what);
  switch (name) {
    case "ready": case "touched": case "changed": return { tell: name };
    case "cover": return { tell: name, on: what === true };
    case "go": { const place = appPlace(what); return place ? { tell: name, place, replace: known.replace === true } : null; }
    case "open": { const open = appOpen(what); return open ? { tell: name, open } : null; }
    case "menu": { const song = appSong(known.song); return song ? { tell: name, song, x: number(known.x, 0, 20_000) ?? 0, y: number(known.y, 0, 20_000) ?? 0 } : null; }
    case "wash": {
      const song = uuid(known.song), colors = some(known.colors, (color) => typeof color === "string" && COLOR.test(color) ? color : undefined, 3);
      return { tell: name, wash: song ? { song } : colors.length === 3 ? { colors: colors as [string, string, string] } : null };
    }
    case "playing": return { tell: name, now: appPlaying(what) };
    case "play": { const play = appPlay(what); return play ? { tell: name, play } : null; }
    case "save": { const path = callPath(known.path); return path ? { tell: name, path, name: text(known.name, 200) ?? "file" } : null; }
    case "keep": { const key = line(known.name, 100); return key && /^[A-Za-z0-9:_-]+$/.test(key) && (known.value === null || typeof known.value === "string" && known.value.length <= 4000) ? { tell: name, name: key, value: known.value as string | null } : null; }
    case "assistant": return { tell: name, text: line(what, 600) ?? "" };
    case "add": { const songs = some(known.songs, uuid, 500), title = text(known.title, 300); return songs.length && title ? { tell: name, title, songs } : null; }
    case "key": {
      const { key, code } = known;
      return typeof key === "string" && KEYS.test(key) ? { tell: name, key: { key, code: line(code, 20) ?? "", shiftKey: known.shiftKey === true, ctrlKey: known.ctrlKey === true, metaKey: known.metaKey === true, altKey: known.altKey === true, repeat: known.repeat === true } } : null;
    }
    default: return null;
  }
}
/** What the page answered when Mint's DJ asked for a set. */
export function readSet(value: unknown): { title: string; songs: { title: string; artist: string }[] } | null {
  const set = raw(value), title = text(set.title, 200);
  return title ? { title, songs: some(set.songs, (item) => { const song = raw(item), name = text(song.title, 300); return name ? { title: name, artist: line(song.artist, 300) ?? "" } : undefined; }, 100) } : null;
}
/** Where a page of a plugin is. Mix was a place of Mint's own before it was a plugin, and links to it go on working. */
export const appPath = (feature: string, { page, item }: AppPlace) => feature === "mix" && page === "mix" ? `/app/mix${item ? `/${item}` : ""}` : `/app/plugin/${encodeURIComponent(feature)}/${page}${item ? `/${item}` : ""}`;
/** How far the sound is now, when it was at `at` a moment ago. */
export const appTime = (now: AppPlaying, since: number) => Math.max(0, Math.min(now.length, now.at + (now.playing && !now.waiting ? since : 0)));
export const songNow = <T extends { at: number }>(list: readonly T[] | undefined, at: number): T | undefined => { let found = list?.[0]; for (const item of list ?? []) if (item.at <= at + 0.01) found = item; return found; };
export type { AppDo, AppPlace, AppPlaying, AppSong, AppTap };
