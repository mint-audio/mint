import { bestOf, type PluginKind, type PluginRow, currentSources } from "@mint/client/plugins";
import { withoutTwins } from "@mint/client/plugin-links";
import type { ProviderResult } from "@/components/app/global-search";
import { importable, searchCatalog, searchPlugins, type CatalogRow } from "./catalog-api";
import type { SongRowSong } from "./song-row";

export function catalogResult(item: CatalogRow): ProviderResult {
  const source = { id: item.provider_id, title: item.title, artist: item.artist, album: item.album,
    music_video_type: item.music_video_type, duration_seconds: item.duration_seconds, artist_ids: item.artist_ids,
    thumbnail_url: item.thumbnail_url };
  return { ...source, importable: importable(source), library: item.library, explicit: item.explicit, also: item.also };
}

export const pluginResult = ({ kind: _kind, provider_id: id, year: _year, ...item }: PluginRow): ProviderResult => ({ id, ...item });
export const ofKind = (rows: readonly PluginRow[], kind: PluginKind) => rows.filter((row) => row.kind === kind).map(pluginResult);

/** The best of both, each song, album or artist once, however many sources have it. */
export function bestOfBoth(catalog: readonly ProviderResult[], plugins: readonly ProviderResult[], most?: number) {
  const one = withoutTwins(catalog, plugins, ({ id }) => id);
  return bestOf(one.catalog, one.plugins, most);
}

export function resultSong(song: ProviderResult): SongRowSong {
  return { videoId: song.id, title: song.title, importable: !!song.importable, artist: song.artist, album: song.album, origin: song.origin,
    thumbnail_url: song.thumbnail_url, duration_seconds: song.duration_seconds, library: song.library, artistIds: song.artist_ids, explicit: song.explicit, also: song.also };
}

/** The best songs beyond the library, from everyone this server asks. Fails only when nobody answered. */
export async function findSongs(query: string, signal: AbortSignal): Promise<SongRowSong[]> {
  const { catalog, plugins } = currentSources();
  const asked = [
    catalog && searchCatalog(query, "ytmusic", "song", "us", signal).then((page) => page.results.map(catalogResult)),
    plugins.some(({ search }) => search.includes("song")) && searchPlugins(query, "song", signal).then(({ results }) => ofKind(results, "song")),
  ].map((found) => found || []);
  const answers = await Promise.allSettled(asked);
  const failed = answers.filter((answer) => answer.status === "rejected");
  const found = answers.map((answer) => answer.status === "fulfilled" ? answer.value : []);
  if (failed.length && !found.flat().length) throw failed[0]!.reason;
  return bestOfBoth(found[0]!, found[1]!, 20).map(resultSong).filter((song) => song.importable);
}
