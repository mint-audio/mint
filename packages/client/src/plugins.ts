/** Music from plugins, for both apps: what they found, where a song came from, and what this server can do at all. */
import * as z from "zod";
import { pictureHosts, pluginPicture } from "./picture";
import { alsoField } from "./plugin-links";

const text = (most: number) => z.string().trim().min(1).max(most);
const maybe = <T extends z.ZodType>(schema: T) => schema.nullable().optional().catch(null).transform((value) => value ?? null);
/** A page outside Mint. Plugins name these, so nothing but a web address may become a link. */
const page = maybe(z.string().max(1200).regex(/^https?:\/\/[^\s/]/i));

/** Where music came from and what its licence asks for. Songs, albums and playlists carry it as `origin`. */
export const originSchema = z.object({
  /** The plugin's name, such as "Free music". */
  from: text(100),
  /** The song's or album's page at the source. */
  link: page,
  license: maybe(z.object({ name: text(100), url: page })),
  /** Whom to name, in the source's words; null when the artist is enough. */
  credit: maybe(text(500)),
});
export type Origin = z.infer<typeof originSchema>;
/** Anything without a usable origin simply has none. */
export const originOf = (value: unknown): Origin | null => originSchema.safeParse(value).data ?? null;

/** Plugins' ids look like the catalog's own, so the same pages open them. */
export const pluginArtistId = /^UCplugin_[A-Za-z0-9_-]{20}$/;
export const pluginAlbumId = /^MPREplugin_[A-Za-z0-9_-]{20}$/;
const songId = /^[A-Za-z0-9_-]{11}$/;

/** Ids of the catalog, for a plugin's row that another source describes. */
const catalogArtistId = /^UC[A-Za-z0-9_-]{1,100}$/;
const catalogAlbumId = /^(MPRE|OLAK)[A-Za-z0-9_-]{1,100}$/;

const kinds = ["song", "album", "artist", "playlist"] as const;
export type PluginKind = typeof kinds[number];
const fits = (kind: PluginKind, id: string, described: boolean) =>
  (kind === "song" ? songId : kind === "artist" ? described ? catalogArtistId : pluginArtistId : described ? catalogAlbumId : pluginAlbumId).test(id);
/** A picture of the catalog's, which also only Mint's server fetches. */
const catalogPicture = (url: string) => url.length <= 2048 && pictureHosts.has(/^https:\/\/([^/?#]+)\//.exec(url)?.[1] ?? "");

/** One search result, in the form that catalog search has. A playlist opens like an album. */
const rowSchema = z.object({
  kind: z.enum(kinds), provider_id: z.string(), title: text(1000), artist: z.string().max(1000).catch(""),
  album: maybe(text(1000)), year: maybe(text(10)), thumbnail_url: maybe(z.string().max(2048)),
  duration_seconds: maybe(z.number().int().positive().max(86_400)),
  artist_ids: z.array(z.string()).catch([]),
  importable: z.boolean().catch(false), explicit: z.boolean().catch(false),
  library: maybe(z.object({ trackId: z.uuid(), stage: text(64), progress: z.number().min(0).max(1) })),
  origin: originSchema,
  /** The name of the source that describes this song, album or artist, where it is linked to one: the row then has
   * that source's ids, picture and names, and the plugin's file is among `also`. */
  described_by: maybe(text(100)),
  /** Other sources that have it, the plugin itself among them for a described row. */
  also: alsoField,
}).transform((row) => {
  const described = !!row.described_by;
  const picture = row.thumbnail_url && (pluginPicture(row.thumbnail_url) || described && catalogPicture(row.thumbnail_url)) ? row.thumbnail_url : null;
  return { ...row, thumbnail_url: picture, artist_ids: row.artist_ids.filter((id) => pluginArtistId.test(id) || described && catalogArtistId.test(id)) };
}).refine((row) => fits(row.kind, row.provider_id, !!row.described_by));
export type PluginRow = z.infer<typeof rowSchema>;
export type PluginResults = { results: PluginRow[]; /** Asks for the results after these. */ next?: string; /** Plugins that gave no answer, so that "nothing found" isn't said for them. */ failed: string[] };

/** Without a kind everything is searched at once; only a search for one kind goes on with `next`. */
export const pluginSearchPath = (query: string, kind: PluginKind | "all" = "all", next?: string) =>
  `/api/plugins/search?q=${encodeURIComponent(query)}&kind=${kind}${next ? `&page=${encodeURIComponent(next)}` : ""}`;
/** Leaves out rows that make no sense. An older server answers with shelves only, which are none of these. */
export function pluginResults(body: unknown): PluginResults {
  const { results, next, failed } = (body ?? {}) as Record<string, unknown>;
  return {
    results: (Array.isArray(results) ? results : []).flatMap((row) => rowSchema.safeParse(row).data ?? []),
    ...(typeof next === "string" && next ? { next } : {}),
    failed: (Array.isArray(failed) ? failed : []).filter((name) => typeof name === "string"),
  };
}

const sourcesSchema = z.object({
  /** Who answers for Mint's own catalog: its search, artists, charts and radio. Null when nobody does. */
  catalog: maybe(text(100)),
  /** Who downloads songs from that catalog. */
  downloads: maybe(text(100)),
  videos: z.boolean(),
  /** Whether lists, files and links can become songs, whoever supplies them. */
  imports: z.boolean(),
  /** Plugins that are on and bring music of their own. */
  plugins: z.array(z.object({ id: z.uuid(), name: text(60), search: z.array(z.enum(kinds)).catch([]), shelves: z.boolean().catch(false) })).catch([]),
});
export type MusicSources = z.infer<typeof sourcesSchema> & {
  /** An older server, which doesn't say whether it has plugins. Its plugin search answers with shelves. */
  older?: true;
};
/** What a server had before it said so. */
const before: MusicSources = { catalog: "the catalog", downloads: "the server", videos: true, imports: true, plugins: [], older: true };
/** Where this server gets music, from the answer of `/api/browser-auth/session`. */
export const musicSources = (session: unknown): MusicSources => sourcesSchema.safeParse((session as { sources?: unknown } | null)?.sources).data ?? before;
/** Whether a search can find more than the library, of one kind or of any. */
export const searchesBeyond = ({ catalog, plugins }: MusicSources, kind?: PluginKind) =>
  !!catalog && kind !== "playlist" || plugins.some(({ search }) => kind ? search.includes(kind) : search.length > 0);
/** No plugin at all: Mint is the library and nothing else. */
export const onlyLibrary = ({ catalog, downloads, plugins }: MusicSources) => !catalog && !downloads && !plugins.length;

/** How far a search for one kind has come with everyone who answers it: "" is the beginning, and who is through is missing. */
export type SearchFrom = { catalog?: string; plugins?: string };
export const searchStart = (sources: MusicSources, kind: PluginKind): SearchFrom => ({
  ...(sources.catalog && kind !== "playlist" ? { catalog: "" } : {}),
  ...(sources.plugins.some(({ search }) => search.includes(kind)) ? { plugins: "" } : {}),
});
type Page<T> = { results: T[]; next?: string };
/** Asks everyone for their next page. Who fails keeps their place, so that trying again asks only them. */
export async function searchOn<T>(from: SearchFrom, catalog: (next?: string) => Promise<Page<T>>, plugins: (next?: string) => Promise<PluginResults>) {
  const ask = async <P extends Page<unknown>>(place: string | undefined, load: (next?: string) => Promise<P>) => {
    if (place === undefined) return {};
    try {
      let page = await load(place || undefined);
      // A page can be left empty, for listeners who only get clean songs.
      for (let more = 0; more < 5 && !page.results.length && page.next; more++) page = await load(page.next);
      return { page, place: page.next };
    } catch { return { place, failed: true }; }
  };
  const [known, own] = await Promise.all([ask(from.catalog, catalog), ask(from.plugins, plugins)]);
  const next: SearchFrom = { ...(known.place === undefined ? {} : { catalog: known.place }), ...(own.place === undefined ? {} : { plugins: own.place }) };
  return { catalog: (known.page?.results ?? []) as T[], plugins: own.page?.results ?? [], silent: own.page?.failed ?? [],
    failed: !!(known.failed || own.failed), ...(Object.keys(next).length ? { next } : {}) };
}
/** The best few of both, the catalog's first; neither can push the other out. */
export const bestOf = <T>(catalog: readonly T[], plugins: readonly T[], most = 10): T[] => {
  const own = plugins.slice(0, Math.max(Math.ceil(most / 2), most - catalog.length));
  return [...catalog.slice(0, most - own.length), ...own];
};
const listed = (names: readonly string[]) => names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : names[0] ?? "";
/** Says which plugins gave no answer. */
export const silentText = (names: readonly string[]) => names.length ? `${listed(names)} didn’t answer.` : "";
/** What a search looks through, for its page while nothing is typed. */
export const searchesText = ({ catalog, plugins }: MusicSources) =>
  `Find songs, artists, albums and playlists in ${listed(["your library", ...(catalog ? [catalog] : []), ...plugins.filter(({ search }) => search.length).map(({ name }) => name)])}.`;
/** What a song's details say about where it came from, one line each. */
export const originLines = ({ from, link, license, credit }: Origin): { label: string; text: string; href: string | null }[] => [
  { label: "Found in", text: from, href: link },
  ...(license ? [{ label: "License", text: license.name, href: license.url }] : []),
  ...(credit ? [{ label: "Credit", text: credit, href: null }] : []),
];
/** The quiet word to admins of a Mint without plugins. */
export const PLUGIN_HINT = "Mint plays the music on your server. Plugins can find more.";

/** Plugins' playlists open on the album page. */
export const pluginPlaylist = (id: string, albumType?: string | null) => pluginAlbumId.test(id) && !/album|single|ep/i.test(albumType ?? "");

let sources = musicSources(null);
const listeners = new Set<() => void>();
/** What this server can do, as its session last said. */
export const currentSources = () => sources;
/** The session is asked for again and again: nothing redraws unless an administrator changed something. */
export function setSources(session: unknown) {
  const next = musicSources(session);
  if (JSON.stringify(next) === JSON.stringify(sources)) return;
  sources = next;
  for (const listener of listeners) listener();
}
export const onSources = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
/** Following looks for new releases in the catalog, which knows nothing of a plugin's artists. */
export const canFollow = (artistId: string) => !!sources.catalog && !pluginArtistId.test(artistId);
/** Radio goes from artist to artist, in the catalog or at a plugin. */
export const canRadio = (artistId?: string | null) => !!sources.catalog || pluginArtistId.test(artistId ?? "");
