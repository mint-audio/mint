import { s } from "../ui/theme";
import { word } from "../ui/looks";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, Pressable, ScrollView, View } from "react-native";
import { Text } from "../ui/text";
import type { Client, Track } from "../types";
import type { CollectionList, CollectionSummary } from "@mint/client";
import { coverUrls } from "@mint/client/library";
import { betterSpelling, searchSuggestions } from "@mint/client/search-identity";
import { filterKind, findPlaylists, lyricMatches, lyricsSearchPath, pickSubtitle, pickVideo, recentPicks, searchFilters, songSearch, withoutPick, withPick,
  type LyricMatch, type RecentPick, type SearchFilter } from "@mint/client/search";
import { findPeopleApi, readFound } from "@mint/client/profiles";
import { alsoOf, withoutTwins } from "@mint/client/plugin-links";
import { bestOf, pluginResults, pluginSearchPath, searchesBeyond, searchesText, searchOn, searchStart, silentText, type PluginKind, type SearchFrom } from "@mint/client/plugins";
import { Art, Button, Chip } from "../ui/primitives";
import { colors } from "../ui/theme";
import { SearchField } from "../ui/primitives";
import { Shelves } from "./HomeScreen";
import { PeopleMatches, PeopleStrip } from "./ProfileScreen";
import { StationGroups } from "./StationScreen";
import { browseAllStyles } from "../ui/cards";
import { Clock, Search as SearchIcon, X } from "../ui/icons";
import { PluginHint } from "../ui/origin";
import { useSources } from "../features/sources";
import { tileRoute } from "../features/discover/tiles";
import { encode, localTiles, playlistTiles as foundPlaylists, providerSong, providerTiles, searchPath, type CatalogResults, type HomeData, type Item, type LocalPage, type Song, type Tile } from "../features/discover/data";
import { playlists } from "../features/library/data";
import { useImportStore } from "../features/catalog/imports";
import { Props, CardGrid, Cards } from "../ui/cards";
import { usePage } from "../hooks/useRequest";
import { Songs } from "../features/discover/SongList";
import { Heading, Tabs } from "../ui/headers";

export function fromLocal(track: Track): Song {
  return { ...track, library: { stage: "ready", trackId: track.id } };
}

function useAfter(ms: number) {
  const [passed, setPassed] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setPassed(true), ms);
    return () => clearTimeout(timer);
  }, [ms]);
  return passed;
}

/** The whole list behind one filter, as far as it was scrolled. */
function useWholeList(client: Client, query: string, kind: PluginKind | null) {
  const sources = useSources(), start = useMemo(() => kind ? searchStart(sources, kind) : {}, [sources, kind]);
  const asks = Object.keys(start).length > 0;
  const [list, setList] = useState<{ start: SearchFrom; rows: Item[]; next?: SearchFrom; failed: boolean; silent: string[] }>();
  const busy = useRef<AbortController>(undefined);
  const load = useCallback(async (rows: Item[], from: SearchFrom) => {
    if (!kind || !asks || busy.current) return;
    const mine = busy.current = new AbortController();
    const read = <T,>(path: string) => client.request<T>(path, "GET", undefined, mine.signal);
    const page = await searchOn<Item>(from, at => read<CatalogResults>(searchPath(query, kind as Exclude<PluginKind, "playlist">, at)),
      at => read(pluginSearchPath(query, kind, at)).then(pluginResults));
    if (busy.current !== mine) return;
    busy.current = undefined;
    setList({ start, rows: [...rows, ...page.catalog, ...page.plugins], next: page.next, failed: page.failed, silent: page.silent });
  }, [client, query, kind, start, asks]);
  useEffect(() => {
    void load([], start);
    return () => { busy.current?.abort(); busy.current = undefined; };
  }, [load, start]);
  const mine = list?.start === start ? list : undefined;
  return { rows: mine?.rows ?? [], next: mine?.next, loading: asks && !mine, failed: !!mine?.failed, silent: mine?.silent ?? [],
    more: () => { if (mine?.next && !mine.failed) void load(mine.rows, mine.next); },
    retry: () => { if (mine?.failed && mine.next) void load(mine.rows, mine.next); else void load([], start); } };
}

function LyricMatches({ screen, matches, onPlay }: Props & { matches: LyricMatch[]; onPlay(match: LyricMatch): void }) {
  if (!matches.length) return null;
  return <><Heading title="Lyrics" />
    {matches.map(match => <Pressable key={match.item.id} accessibilityRole="button" accessibilityLabel={`${match.item.title}: ${match.line}`} onPress={() => onPlay(match)}
      style={({ pressed }) => [s.song, pressed && { backgroundColor: colors.hover }]}>
      <Art uri={screen.client.url(match.item.thumb)} size={48} />
      <View style={s.grow}>
        <Text numberOfLines={2} style={s.label}>“{match.line}”</Text>
        <Text numberOfLines={1} style={s.muted}>{[match.item.title, match.item.artist].filter(Boolean).join(" · ")}</Text>
      </View>
    </Pressable>)}
  </>;
}

const playlistTile = (item: Pick<CollectionSummary, "id" | "title" | "artworkUrl" | "artworkUrls">): Tile => ({ kind: "playlist", id: item.id, title: item.title, imageUrl: coverUrls(item)[0], artworkUrls: coverUrls(item) });

/** One list, as on the web: your library first, then everything else Mint can find and play. A filter goes on through its whole list. */
export function Results({ screen, query, filter, recent, pick, opened }: Props & {
  query: string; filter: SearchFilter; recent: string[]; pick(query: string): void; opened(pick: RecentPick): void;
}) {
  const { client } = screen, all = filter === "All";
  const library = (type: string) => `/api/player/catalog?kind=library&q=${encode(query)}&type=${type}&size=${all ? 30 : 100}`;
  // This remounts for each query, so typing on starts both waits again. The library answers at once.
  const typed = useAfter(120), settled = useAfter(350);
  const tracks = usePage<LocalPage>(client, typed ? library("track") : "", true);
  const artists = usePage<LocalPage>(client, typed ? library("artist") : "", true);
  const albums = usePage<LocalPage>(client, typed ? library("album") : "", true);
  const sources = useSources(), { catalog } = sources, own = searchesBeyond({ ...sources, catalog: null });
  const remote = usePage<CatalogResults>(client, settled && catalog ? searchPath(query, "song") : "", true);
  const mixed = usePage<CatalogResults>(client, settled && catalog ? searchPath(query, "mixed") : "", true);
  const lists = usePage<Partial<CollectionList>>(client, playlists);
  const lyrics = usePage<unknown>(client, settled ? lyricsSearchPath(query) : "", true);
  const extra = usePage<unknown>(client, settled && (own || sources.older && all) ? pluginSearchPath(query) : "", true);
  const others = usePage<unknown>(client, settled ? findPeopleApi(query) : "", true), members = useMemo(() => others.data ? readFound(others.data).playlists : [], [others.data]);
  const shelves = sources.older && all ? (extra.data as Pick<HomeData, "shelves"> | undefined)?.shelves ?? [] : [];
  const plugins = useMemo(() => pluginResults(extra.data), [extra.data]);
  const found = (kind: PluginKind): Item[] => plugins.results.filter(row => row.kind === kind);
  const whole = useWholeList(client, query, settled ? filterKind[filter] : null);
  const unique = (tiles: Tile[]) => tiles.filter((tile, i) =>
    tiles.findIndex(other => other.id === tile.id || other.title.toLowerCase() === tile.title.toLowerCase() && other.subtitle === tile.subtitle) === i);
  // A plugin's row that another source describes has the catalog's id, and is shown once.
  const read = (rows: Item[]) => rows.map(row => ({ ...row, also: alsoOf(row.also) }));
  const both = (catalog: Item[], kind: PluginKind, most?: number) => {
    const one = withoutTwins(read(catalog), read(found(kind)), row => row.provider_id);
    return bestOf(one.catalog, one.plugins, most);
  };
  const named = (kind: "artist" | "album") => providerTiles([...both((mixed.data?.results ?? []).filter(row => row.kind === kind), kind, 20), ...filterKind[filter] === kind ? whole.rows : []], kind);
  const artistTiles = unique([...localTiles(artists.data?.items ?? [], "artist"), ...named("artist")]);
  const albumTiles = unique([...localTiles(albums.data?.items ?? [], "album"), ...named("album")]);
  const playlistTiles = [...findPlaylists(lists.data?.collections ?? [], query).map(playlistTile), ...members.map(one => ({ ...playlistTile(one), subtitle: one.ownerName })),
    ...foundPlaylists(filter === "Playlists" ? whole.rows : found("playlist"))];
  const lines = useMemo(() => lyricMatches(lyrics.data), [lyrics.data]);
  const songs = (tracks.data?.items ?? []).map(fromLocal);
  const ids = new Set(songs.map(song => song.library?.trackId)), seen = new Set<string>();
  const known = both(remote.data?.results ?? [], "song", 20), later = filter === "Songs" ? whole.rows : [];
  // The server checks a song against the first results of its search; one found further down gets a search of its own.
  const provider = [...known.map(row => ({ row, context: { query } })), ...later.map(row => ({ row, context: { query: songSearch(row.title, row.artist) } }))]
    .filter(({ row }) => (!row.library || !ids.has(row.library.trackId)) && !seen.has(row.provider_id) && seen.add(row.provider_id))
    .map(({ row, context }) => providerSong(row, context));
  const names = [...artistTiles, ...albumTiles, ...songs, ...provider].map(item => item.title);
  const suggestions = searchSuggestions(query, recent, names);
  const corrected = betterSpelling(query, remote.data?.corrected, mixed.data?.corrected);
  const further = { songs: catalog ? [remote] : [], names: catalog ? [mixed] : [], plugins: own ? [extra] : [] };
  const pages: { data?: unknown; failed: boolean; retry(): void }[] = all ? [tracks, artists, albums, ...further.songs, ...further.names, ...further.plugins]
    : [...filter === "Playlists" ? [lists] : filter === "Songs" ? [tracks, ...further.songs, ...further.plugins] : [filter === "Artists" ? artists : albums, ...further.names, ...further.plugins], { data: !whole.loading && !whole.failed || undefined, failed: whole.failed, retry: whole.retry }];
  const loading = pages.some(page => !page.data && !page.failed);
  // Scrolling on has its own message, at the end of the list.
  const failed = pages.filter(page => page.failed && !(page.retry === whole.retry && whole.rows.length));
  const tiles = filter === "Artists" ? artistTiles : filter === "Albums" ? albumTiles : filter === "Playlists" ? playlistTiles : null;
  const heard = songs.length + provider.length + lines.length, silent = silentText(all ? plugins.failed : whole.silent);
  const empty = !(tiles ? tiles.length : all ? artistTiles.length + albumTiles.length + playlistTiles.length + shelves.length + heard : heard);
  const open = (tile: Tile) => opened({ id: tile.id, kind: tile.kind as RecentPick["kind"], title: tile.title,
    subtitle: tile.kind === "album" ? tile.subtitle?.split(" · ")[0] ?? "" : "", thumb: tile.imageUrl ?? null });
  const played = (id: string | null | undefined, song: Pick<Song, "title" | "artist" | "thumb">) => {
    if (id) opened({ id, kind: "song", title: song.title, subtitle: song.artist, thumb: song.thumb ?? null });
  };
  const header = <>
    {!!suggestions.length && <ScrollView horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled"
      accessibilityLabel="Suggestions" contentContainerStyle={browseAllStyles.suggestions}>
      {suggestions.map(text => <Chip key={text} label={text} onPress={() => pick(text)} />)}
    </ScrollView>}
    {corrected && <Pressable accessibilityRole="button" onPress={() => pick(corrected)} style={browseAllStyles.spelling}>
      <Text style={browseAllStyles.recentText}>Did you mean <Text style={{ color: colors.mint }}>{corrected}</Text>?</Text>
    </Pressable>}
    {loading && empty && <ActivityIndicator style={s.space} color={colors.mint} />}
    {!!failed.length && <View style={s.actions}>
      <Text style={s.muted}>Some results couldn’t load.</Text>
      <Button label="Try again" onPress={() => failed.forEach(page => page.retry())} />
    </View>}
    {!!silent && !failed.length && <View style={s.actions}>
      <Text style={s.muted}>{silent}</Text>
      <Button label="Try again" onPress={all ? extra.retry : whole.retry} />
    </View>}
    {all && <>
      <Cards screen={screen} title="Artists" tiles={artistTiles} onOpen={open} />
      <Cards screen={screen} title="Albums" tiles={albumTiles} onOpen={open} />
      <Cards screen={screen} title="Playlists" tiles={playlistTiles} onOpen={open} />
      <Shelves screen={screen} shelves={shelves} />
      {settled && <PeopleMatches screen={screen} typed={query} />}
    </>}
    {!tiles && <LyricMatches screen={screen} matches={lines} onPlay={({ item, positionMs }) => {
      const track = item as Track;
      played(track.id, track);
      screen.player.play([track], 0, (positionMs ?? 0) / 1000);
    }} />}
    {all && !!(songs.length + provider.length) && <Heading title="Songs" />}
    {!loading && !failed.length && !silent && empty && (filter === "Playlists" && !searchesBeyond(sources, "playlist") ? <Heading title="No matches" subtitle="None of your playlists has that name." />
      : <Heading title="No matches" subtitle={filter === "Playlists" ? "Try another name." : "Try another song, album or artist."} />)}
  </>;
  const footer = !whole.next && !(whole.failed && whole.rows.length) ? null : whole.failed ? <View style={s.actions}>
    <Text style={s.muted}>More results couldn’t load.</Text>
    <Button label="Try again" onPress={whole.retry} />
  </View> : <ActivityIndicator style={s.space} color={colors.mint} />;
  return tiles ? <CardGrid key={filter} screen={screen} tiles={tiles} header={header} footer={footer} onOpen={open} onEnd={whole.more} />
    : <Songs key={filter} screen={screen} songs={[...songs, ...provider]} header={header} footer={footer} onEnd={whole.more}
      onPlay={song => played(song.videoId || song.library?.trackId, song)} />;
}

const picksKey = "search:picks";

/** What was opened from a search, or on a new phone the words that were searched. */
function Recent({ screen, recent, pick, clear }: Props & { recent: string[]; pick(query: string): void; clear(): void }) {
  const { client } = screen, store = useImportStore();
  const [picks, setPicks] = useState(() => recentPicks(client.read(picksKey)));
  const save = (next: RecentPick[]) => { client.write(picksKey, next); setPicks(next); };
  const open = (chosen: RecentPick) => {
    save(withPick(picks, chosen));
    const { id, kind, title, subtitle: artist, thumb } = chosen, videoId = pickVideo(chosen);
    if (kind !== "song") screen.go(tileRoute({ kind, id, title }));
    else if (videoId) store?.play([{ videoId, title, importable: true }], 0, { query: songSearch(title, artist) });
    else screen.player.play([{ id, title, artist, thumb: thumb ?? undefined }], 0);
  };
  if (!picks.length && !recent.length) return null;
  return <View style={browseAllStyles.recent} accessibilityLabel="Recent searches">
      <View style={browseAllStyles.recentHead}>
        <Clock size={20} color={colors.muted} />
        <Text style={[browseAllStyles.heading, { flex: 1 }]}>Recent searches</Text>
        <Pressable accessibilityRole="button" onPress={() => { save([]); clear(); }} style={browseAllStyles.clearAll}><Text style={browseAllStyles.clearAllText}>Clear all</Text></Pressable>
      </View>
      {picks.map(chosen => <View key={`${chosen.kind}:${chosen.id}`} style={s.inline}>
        <Pressable accessibilityRole="button" accessibilityLabel={`${chosen.title}, ${pickSubtitle(chosen)}`} onPress={() => open(chosen)}
          style={({ pressed }) => [browseAllStyles.recentRow, s.grow, pressed && { backgroundColor: colors.hover }]}>
          <Art uri={client.url(chosen.thumb)} size={48} round={chosen.kind === "artist"} />
          <View style={s.grow}>
            <Text numberOfLines={1} style={s.label}>{chosen.title}</Text>
            <Text numberOfLines={1} style={s.muted}>{pickSubtitle(chosen)}</Text>
          </View>
        </Pressable>
        <Pressable accessibilityRole="button" accessibilityLabel={`Remove ${chosen.title} from recent searches`} hitSlop={4} onPress={() => save(withoutPick(picks, chosen))} style={browseAllStyles.remove}>
          <X size={18} color={colors.muted} />
        </Pressable>
      </View>)}
      {!picks.length && recent.slice(0, 6).map(query => <Pressable key={query} accessibilityRole="button" onPress={() => pick(query)}
        style={({ pressed }) => [browseAllStyles.recentRow, pressed && { backgroundColor: colors.hover }]}>
        <View style={browseAllStyles.recentIcon}><SearchIcon size={18} color={colors.muted} /></View>
        <Text numberOfLines={1} style={browseAllStyles.recentText}>{query}</Text>
      </Pressable>)}
    </View>;
}

/** This remounts for each query, so typing on starts the wait again. */
function PeoplePage({ screen, typed }: Props & { typed: string }) {
  return <PeopleMatches only screen={screen} typed={useAfter(350) ? typed : ""} />;
}

export function Search({ screen }: Props) {
  const { client, route } = screen;
  const [text, setText] = useState(route.id ?? "");
  const [filter, setFilter] = useState<SearchFilter>("All"), sources = useSources();
  const normalized = text.trim().replace(/\s+/g, " ");
  const [recent, setRecent] = useState(() => client.read<string[]>("search:recent") ?? []);
  function save(next: string[]) {
    setRecent(next);
    client.write("search:recent", next);
  }
  const submit = () => {
    if (!normalized) return;
    save([normalized, ...recent.filter(q => q !== normalized)].slice(0, 8));
  };
  const opened = (pick: RecentPick) => {
    submit();
    client.write(picksKey, withPick(recentPicks(client.read(picksKey)), pick));
  };
  return <View style={s.grow}>
    {/* Opened from a name, the page has a bar with its title. */}
    {!route.id && <Text accessibilityRole="header" style={s.searchTitle}>{word("search", "Search")}</Text>}
    <SearchField value={text} onChange={setText} onSubmit={submit} />
    {!normalized ? <ScrollView keyboardShouldPersistTaps="handled">
      <View style={browseAllStyles.landing}>
        <Recent screen={screen} recent={recent} pick={setText} clear={() => save([])} />
        <PeopleStrip screen={screen} />
        {sources.catalog ? <StationGroups screen={screen} /> : <View style={{ gap: 12 }}>
          <Text style={[s.muted, { fontSize: 15, lineHeight: 22 }]}>{searchesText(sources)}</Text>
          <PluginHint client={client} />
        </View>}
      </View>
    </ScrollView> : <>
      <View><Tabs labels={[...searchFilters]} active={searchFilters.indexOf(filter)} select={i => setFilter(searchFilters[i])} /></View>
      {filter === "People" ? <PeoplePage key={normalized} screen={screen} typed={normalized} /> : <Results key={normalized} screen={screen} query={normalized} filter={filter} recent={recent} pick={setText} opened={opened} />}
    </>}
  </View>;
}
