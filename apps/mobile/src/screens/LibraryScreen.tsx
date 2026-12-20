// "Your Library": title with search, create and the account avatar; colourful shortcuts; then filter chips
// and every playlist, blend, saved album and followed artist as rows or cards.
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useFocusEffect } from "@react-navigation/native";
import { FlatList, Pressable, RefreshControl, ScrollView, StyleSheet, View } from "react-native";
import { Text, TextInput } from "../ui/text";
import { Avatar, usePeople } from "../features/social/avatar";
import { LinearGradient } from "expo-linear-gradient";
import { ArrowDownCircle, ArrowUpDown, Disc3, Folder as FolderIcon, Heart, History, LayoutGrid, List, ListMusic, MoreHorizontal, Pin, Plus, Search, Sparkles, UserRound, Users, X } from "../ui/icons";
import { Art, Button, PlaylistArt, TileArt } from "../ui/primitives";
import { colors as c, styles as themed, tint as themeTint, worn } from "../ui/theme";
import { skin, word } from "../ui/looks";
import { PlaylistForm } from "../features/library/controls";
import { FolderMenu, ItemMenu, NameSheet } from "../features/library/ItemMenu";
import { useResource } from "../features/library/hooks";
import { music, playlists, type Artist, type Collections, type Summary } from "../features/library/data";
import type { Route, ScreenProps } from "../types";
import { LIKED_COLORS } from "@mint/client/home";
import { coverUrls, pinnedIn, plural, sortLibrary, timeMs, type LibraryEntry, type LibraryFilter } from "@mint/client/library";
import { playlistCode } from "@mint/client/playlists";
import { searchesBeyond } from "@mint/client/plugins";
import { stationKind, type Cover } from "@mint/client/stations";
import { useFeatureTiles } from "../features/plugins/places";
import { useSources } from "../features/sources";
import { loadStations, savedStations, useStations } from "../features/stations/store";
import { MintCover } from "../ui/cover";
import { useSheet } from "../ui/sheets";
import { onRightClick, over, useColumns, useWide } from "../hooks/useRoom";

export type Layout = "grid" | "list";

export type Album = { id: string; title: string; artist: string; artworkUrl: string | null; savedAt: string };

export type Blend = { id: string; name: string; memberCount: number; trackCount: number; artworkUrls: string[]; status: string; updatedAt?: string; refreshedAt: string | null };

export type Entry = LibraryEntry & {
  key: string; id: string; cover?: Cover; artworkUrl: string | null; /** Playlist and Blend covers. */ covers?: string[]; route: Route; playlist?: Summary;
};

export const filters: { id: LibraryFilter; label: string }[] = [
  { id: "all", label: "All" }, { id: "playlists", label: "Playlists" }, { id: "blends", label: "Blends" },
  { id: "albums", label: "Albums" }, { id: "stations", label: "Stations" }, { id: "artists", label: "Artists" },
];

const tiles = [
  { kind: "likes", label: "Liked Songs", icon: Heart, colors: LIKED_COLORS },
  { kind: "downloads", label: "Downloads", icon: ArrowDownCircle, colors: ["#12a06b", "#0c6b5e"] },
  { kind: "history", label: "Listening history", icon: History, colors: ["#f0803c", "#c23a3a"] },
  { kind: "social", label: "Jams & Blends", icon: Users, colors: ["#e0457b", "#8a2c8f"] },
] as const;

/** Everything in the library, sorted and narrowed down: for this page and the sidebar of a wide window. */
export function useEntries(screen: Pick<ScreenProps, "client">, { revision, filter, folderId = "", alpha = false, query = "" }: {
  revision: number; filter: LibraryFilter; folderId?: string; alpha?: boolean; query?: string;
}) {
  const { client } = screen;
  const library = useResource<Collections>(client, playlists, revision);
  const albums = useResource<{ albums: Album[] }>(client, `${music}/albums`, revision);
  const follows = useResource<{ artists: Artist[] }>(client, `${music}/artist-follows`, revision);
  const blends = useResource<{ blends: Blend[] }>(client, "/api/blends", revision);
  const { stations } = useStations(client);
  const folders = library.data?.folders ?? [];
  const folder = filter === "playlists" ? folders.find(item => item.id === folderId) : undefined;
  const entries = useMemo<Entry[]>(() => {
    const pinned = pinnedIn(library.data?.pins);
    const all: Entry[] = [
      ...(library.data?.collections ?? []).filter(p => !folder || p.folderId === folder.id).map((p): Entry => ({
        key: `p:${p.id}`, id: p.id, kind: "playlist", title: p.title, artworkUrl: null, covers: coverUrls(p), pinned: p.pinned, at: timeMs(p.updatedAt), playlist: p,
        subtitle: p.role !== "owner" ? "Shared with you" : p.rules ? "Smart playlist" : "Playlist",
        route: { kind: "playlist", id: p.id, title: p.title },
      })),
      ...(blends.data?.blends ?? []).map((b): Entry => ({
        key: `b:${b.id}`, id: b.id, kind: "blend", title: b.name, artworkUrl: null, covers: coverUrls(b), pinned: pinned("blend", b.id), at: timeMs(b.updatedAt ?? b.refreshedAt),
        subtitle: `Blend · ${plural(b.memberCount, "member")}`, route: { kind: "blend", id: b.id, title: b.name },
      })),
      ...(albums.data?.albums ?? []).map((a): Entry => ({
        key: `a:${a.id}`, id: a.id, kind: "album", title: a.title, subtitle: `Album · ${a.artist}`, artworkUrl: a.artworkUrl, pinned: pinned("album", a.id), at: timeMs(a.savedAt),
        route: { kind: "album", id: a.id, title: a.title },
      })),
      ...savedStations(stations).map((station): Entry => ({
        key: `s:${station.id}`, id: station.id, kind: "station", title: station.title, subtitle: `${stationKind(station)} · Mint`, artworkUrl: null, cover: station.cover, pinned: pinned("station", station.id), at: timeMs(station.savedAt),
        route: { kind: "station", id: station.id, title: station.title },
      })),
      ...(follows.data?.artists ?? []).map((a): Entry => ({
        key: `r:${a.id}`, id: a.id, kind: "artist", title: a.name, subtitle: "Artist", artworkUrl: a.thumbnailUrl, pinned: pinned("artist", a.id), at: timeMs(a.followedAt),
        route: { kind: "artist", id: a.id, title: a.name },
      })),
    ];
    return sortLibrary(all, filter, alpha ? "alpha" : "recent", query);
  }, [library.data, blends.data, albums.data, follows.data, stations, folder, filter, alpha, query]);
  return { library, folders, folder, entries };
}

export default function LibraryHome(screen: ScreenProps) {
  const me = usePeople()?.me;
  const { client, go, notify, offline } = screen, sources = useSources(), { catalog } = sources;
  const [revision, setRevision] = useState(0);
  const refresh = useCallback(() => setRevision(value => value + 1), []);
  const opened = useRef(false);
  useFocusEffect(useCallback(() => {
    if (opened.current) { refresh(); void loadStations(client); }
    opened.current = true;
  }, [refresh, client]));
  const [filter, setFilter] = useState<LibraryFilter>("all");
  const [alpha, setAlpha] = useState(false);
  const [query, setQuery] = useState("");
  const [layout, setLayout] = useState<Layout>(() => client.read<Layout>("libraryLayout") ?? "list");
  const [searching, setSearching] = useState(false);
  const [creating, setCreating] = useState(false);
  const [busy, setBusy] = useState(false);
  const [folderId, setFolderId] = useState("");
  const open = useSheet();
  const { columns, size: card } = useColumns(200), tile = useColumns(230).size, extras = useFeatureTiles(), wide = useWide();
  const { library, folders, folder, entries } = useEntries(screen, { revision, filter, folderId, alpha, query });
  const showLiked = !folder && (filter === "playlists" || (filter === "all" && !!query.trim())) && (!query.trim() || "liked songs".includes(query.trim().toLowerCase()));
  const pickLayout = (next: Layout) => { setLayout(next); client.write("libraryLayout", next); };
  async function create(data: { title: string; description: string }) {
    if (busy) return;
    setBusy(true);
    try {
      const { id } = await client.request<{ id: string }>(playlists, "POST", data);
      setCreating(false);
      go({ kind: "playlist", id, title: data.title });
    } catch (failure) { notify(failure instanceof Error ? failure.message : "Couldn’t create the playlist."); }
    finally { setBusy(false); }
  }
  async function openShared(text: string) {
    const code = playlistCode(text);
    if (!code) throw new Error("That isn’t a playlist link. Copy the whole link and try again.");
    const { id, title } = await client.request<{ id: string; title: string }>(`${music}/shared-playlists/${code}`, "POST");
    setCreating(false);
    go({ kind: "playlist", id, title });
  }
  const error = library.error;
  const show = useRef((_: Entry) => {});
  show.current = entry => open(close => <ItemMenu entry={entry} folders={folders} screen={screen} refresh={refresh} close={close} />);
  const [menu] = useState(() => (entry: Entry) => show.current(entry));
  const rows = useMemo(() => {
    if (!library.data) return [];
    const all: (Entry | "liked")[] = showLiked ? ["liked", ...entries] : entries, across = layout === "grid" ? columns : 1;
    return Array.from({ length: Math.ceil(all.length / across) }, (_, i) => all.slice(i * across, (i + 1) * across));
  }, [library.data, showLiked, entries, layout, columns]);

  // Only the rows near the screen exist, however large the library is.
  return <FlatList data={rows} contentContainerStyle={st.page} keyboardShouldPersistTaps="handled" windowSize={7}
    keyExtractor={row => row[0] === "liked" ? "liked" : row[0].key}
    renderItem={({ item: row }) => <View style={layout === "grid" ? st.grid : st.list}>
      {row.map(entry => entry === "liked" ? <Liked key="liked" layout={layout} size={card} count={screen.liked.size} onPress={() => go({ kind: "likes", title: "Liked Songs" })} />
        // The web reveals card play buttons only on hover, so touch layouts open the item instead.
        : <Item key={entry.key} entry={entry} layout={layout} size={card} client={client} go={go} menu={menu} />)}
    </View>}
    refreshControl={<RefreshControl tintColor={c.mint} refreshing={false} onRefresh={refresh} />}
    ListHeaderComponent={<>
    <View style={st.top}>
      <Text accessibilityRole="header" style={st.topTitle} numberOfLines={1} adjustsFontSizeToFit>{word("library", "Your Library")}</Text>
      <Pressable accessibilityRole="button" accessibilityLabel={searching ? "Close library search" : "Search your library"} hitSlop={4}
        onPress={() => { setSearching(!searching); setQuery(""); }} style={({ pressed }) => [st.icon, pressed && { backgroundColor: c.hover }]}>
        {searching ? <X size={24} color={c.text} /> : <Search size={24} color={c.text} />}
      </Pressable>
      <Pressable accessibilityRole="button" accessibilityLabel="Create playlist" disabled={offline} hitSlop={4}
        onPress={() => setCreating(!creating)} style={({ pressed }) => [st.icon, pressed && { backgroundColor: c.hover }, offline && { opacity: 0.4 }]}>
        <Plus size={26} color={c.text} />
      </Pressable>
      <Pressable accessibilityRole="button" accessibilityLabel="Settings" hitSlop={4} onPress={() => go({ kind: "settings", title: "Settings" })}
        style={({ pressed }) => [{ marginLeft: 6 }, pressed && { transform: [{ scale: 0.94 }] }]}>
        <Avatar person={{ userId: client.user.id, name: me?.name || client.user.name || client.user.email || "?" }} />
      </Pressable>
    </View>
    {searching && <View style={st.search}>
      <Search size={18} color={c.muted} />
      <TextInput autoFocus value={query} onChangeText={setQuery} placeholder="Find in your library" placeholderTextColor={c.muted}
        accessibilityLabel="Find in your library" style={st.searchInput} autoCorrect={false} />
    </View>}
    {creating && <View style={{ marginBottom: 16 }}><PlaylistForm busy={busy} close={() => setCreating(false)} save={create} />
      <View style={{ marginTop: 10, alignItems: "flex-start" }}><Button label="Open a shared link" disabled={busy} onPress={() => open(close =>
        <NameSheet title="Open a shared playlist" label="Paste the link" initial="" max={1000} action="Open" close={close} save={openShared} />)} /></View></View>}

    {!query.trim() && filter === "all" && <View style={st.tiles}>
      {tiles.map(({ kind, label, icon: Icon, colors: tint }) => {
        const detail = kind === "likes" ? plural(screen.liked.size, "song") : kind === "downloads" ? plural(screen.downloads.length, "song") : undefined;
        return <Pressable key={kind} accessibilityRole="button" accessibilityLabel={label} onPress={() => go({ kind, title: label })}
          style={({ pressed }) => [{ width: tile }, pressed && { opacity: 0.85, transform: [{ scale: 0.98 }] }]}>
          <LinearGradient colors={skin() ? ["transparent", "transparent"] : tint} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={[st.tile, skin()?.face]}>
            <View pointerEvents="none" style={st.tileGlyph}><Icon size={64} color={skin() ? themeTint(0.16) : "rgba(255,255,255,0.18)"} /></View>
            <Text numberOfLines={1} style={[st.tileTitle, skin()?.faceText]}>{label}</Text>
            {!!detail && <Text style={[st.tileDetail, skin()?.faceText]}>{detail}</Text>}
          </LinearGradient>
        </Pressable>;
      })}
      {/* A wide window has them at its side. */}
      {!wide && extras.map(({ key, label, icon: Icon, colors: tint, route }) => <Pressable key={key} accessibilityRole="button" accessibilityLabel={label} onPress={() => go(route)}
        style={({ pressed }) => [{ width: tile }, pressed && { opacity: 0.85, transform: [{ scale: 0.98 }] }]}>
        <LinearGradient colors={skin() ? ["transparent", "transparent"] : tint} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={[st.tile, skin()?.face]}>
          <View pointerEvents="none" style={st.tileGlyph}><Icon size={64} color={skin() ? themeTint(0.16) : "rgba(255,255,255,0.18)"} /></View>
          <Text numberOfLines={1} style={[st.tileTitle, skin()?.faceText]}>{label}</Text>
        </LinearGradient>
      </Pressable>)}
    </View>}

    <ScrollView horizontal showsHorizontalScrollIndicator={false} style={st.bleed} contentContainerStyle={st.filters}>
      {filters.map(({ id, label }) => <Pressable key={id} accessibilityRole="button" accessibilityState={{ selected: filter === id }}
        onPress={() => setFilter(id)} style={[st.filter, filter === id && { backgroundColor: c.mint }]}>
        <Text style={[st.filterText, filter === id && { color: c.ink }]}>{label}</Text>
      </Pressable>)}
    </ScrollView>
    {filter === "playlists" && !!folders.length && <ScrollView horizontal showsHorizontalScrollIndicator={false} style={[st.bleed, { marginTop: 10 }]} contentContainerStyle={st.filters}>
      {folders.map(item => <Pressable key={item.id} accessibilityRole="button" accessibilityLabel={`Folder ${item.title}`} accessibilityState={{ selected: folder === item }}
        onPress={() => setFolderId(folder === item ? "" : item.id)} style={[st.filter, { flexDirection: "row", alignItems: "center", gap: 6 }, folder === item && { backgroundColor: c.text }]}>
        <FolderIcon size={15} color={folder === item ? c.ink : c.muted} />
        <Text numberOfLines={1} style={[st.filterText, { maxWidth: 200 }, folder === item && { color: c.ink }]}>{item.title}</Text>
      </Pressable>)}
      {folder && <Pressable accessibilityRole="button" accessibilityLabel={`More options for ${folder.title}`} hitSlop={6} style={[st.filter, { paddingHorizontal: 10 }]}
        onPress={() => open(close => <FolderMenu folder={folder} screen={screen} refresh={refresh} close={close} />)}><MoreHorizontal size={18} color={c.text} /></Pressable>}
    </ScrollView>}
    <View style={st.tools}>
      <Pressable accessibilityRole="button" accessibilityLabel={`Sort library: ${alpha ? "A–Z" : "Recents"}`} onPress={() => setAlpha(!alpha)} hitSlop={10} style={st.sort}>
        <ArrowUpDown size={16} color={c.text} /><Text style={st.sortText}>{alpha ? "A–Z" : "Recents"}</Text>
      </Pressable>
      <Pressable accessibilityRole="button" accessibilityLabel={layout === "grid" ? "List view" : "Grid view"} hitSlop={6}
        onPress={() => pickLayout(layout === "grid" ? "list" : "grid")} style={st.icon}>
        {layout === "grid" ? <List size={20} color={c.text} /> : <LayoutGrid size={20} color={c.text} />}
      </Pressable>
    </View>

    {!!error && <Text accessibilityRole="alert" style={st.error}>{error} <Text style={{ textDecorationLine: "underline" }} onPress={refresh}>Try again</Text></Text>}
    </>}
    ListEmptyComponent={!library.data ? error ? null : <Skeleton layout={layout} size={card} /> : <View style={st.empty}>
        <Sparkles size={32} color={c.mint} />
        <Text style={st.emptyTitle}>{query ? `Nothing matches “${query}”` : folder ? "This folder is empty" : "Nothing here yet"}</Text>
        <Text style={st.emptyText}>{query ? "Try a different search or filter." : folder ? "Tap the dots on a playlist and choose Move to folder." : catalog ? "Create a playlist, save an album, or follow an artist to fill your library." : "Create a playlist or save an album to fill your library."}</Text>
        {(!!query || !!folder || searchesBeyond(sources)) && <Pressable accessibilityRole="button" onPress={() => query ? (setQuery(""), setFilter("all")) : folder ? setFolderId("") : go({ kind: "search" })}
          style={[st.pill, !query && { backgroundColor: c.mint }]}>
          <Text style={[st.pillText, !query && { color: c.ink }]}>{query ? "Clear filters" : folder ? "Show all playlists" : "Find music"}</Text>
        </Pressable>}
      </View>} />;
}

export function Liked({ layout, size, count, onPress }: { layout: Layout; size: number; count: number; onPress(): void }) {
  const grid = layout === "grid";
  const art = grid ? size - 16 : 56;
  return <Pressable accessibilityRole="button" accessibilityLabel="Liked Songs" onPress={onPress}
    style={({ pressed }) => [grid ? [st.cardGrid, { width: size }] : st.cardRow, pressed && { backgroundColor: c.hover }]}>
    <TileArt liked size={art} radius={12} />
    <View style={grid ? undefined : { flex: 1, minWidth: 0 }}>
      <Text numberOfLines={1} style={st.name}>Liked Songs</Text>
      <Text numberOfLines={1} style={st.sub}>Playlist · {count ? plural(count, "song") : "Your favorites"}</Text>
    </View>
  </Pressable>;
}

export const Item = React.memo(function Item({ entry, layout, size, client, go, menu: open }: {
  entry: Entry; layout: Layout; size: number; client: ScreenProps["client"]; go: ScreenProps["go"]; menu(entry: Entry): void;
}) {
  const menu = () => open(entry);
  const grid = layout === "grid";
  const art = grid ? size - 16 : 56;
  const round = entry.kind === "artist";
  const Icon = entry.kind === "artist" ? UserRound : entry.kind === "album" ? Disc3 : entry.kind === "blend" ? Users : ListMusic;
  return <View style={grid ? { width: size } : undefined} {...onRightClick(menu)}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${entry.pinned ? "Pinned. " : ""}${entry.title}, ${entry.subtitle}`} accessibilityHint="Hold for more options." onPress={() => go(entry.route)} onLongPress={menu}
      style={state => [grid ? st.cardGrid : st.cardRow, grid && round && { alignItems: "center" }, (state.pressed || over(state)) && { backgroundColor: c.hover }]}>
      <View style={[st.cover, { width: art, height: art, borderRadius: round ? art / 2 : 12 * worn().roundness }]}>
        {entry.cover ? <MintCover cover={entry.cover} size={art} radius={12} /> : entry.covers?.length ? <PlaylistArt uris={entry.covers.map(url => client.url(url)!)} size={art} radius={12} />
          : entry.artworkUrl ? <Art uri={client.url(entry.artworkUrl)} size={art} round={round} radius={12} />
          : <Icon size={grid ? 32 : 22} color={c.muted} />}
      </View>
      <View style={grid ? { alignSelf: "stretch" } : { flex: 1, minWidth: 0, paddingRight: 40 }}>
        <Text numberOfLines={1} style={[st.name, grid && round && { textAlign: "center" }]}>{entry.title}</Text>
        <View style={[st.subRow, grid && round && { justifyContent: "center" }]}>
          {entry.pinned && <Pin size={11} color={c.mint} fill={c.mint} />}
          <Text numberOfLines={1} style={[st.sub, { flexShrink: 1 }]}>{entry.subtitle}</Text>
        </View>
      </View>
    </Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel={`More options for ${entry.title}`} hitSlop={6} onPress={menu}
      style={[st.more, grid ? { right: 12, top: 12, backgroundColor: "rgba(17,19,20,0.7)" } : { right: -8, top: 18 }]}>
      <MoreHorizontal size={16} color={c.text} />
    </Pressable>
  </View>;
});

export function Skeleton({ layout, size }: { layout: Layout; size: number }) {
  const grid = layout === "grid";
  return <View accessibilityLabel="Loading your library" style={grid ? st.grid : st.list}>
    {Array.from({ length: 6 }, (_, i) => <View key={i} style={grid ? { width: size, padding: 8, gap: 8 } : { flexDirection: "row", gap: 14, paddingVertical: 8, alignItems: "center" }}>
      <View style={{ width: grid ? size - 16 : 56, height: grid ? size - 16 : 56, borderRadius: 12, backgroundColor: c.elevated }} />
      <View style={{ gap: 6, flex: grid ? undefined : 1 }}>
        <View style={{ height: 14, width: "75%", borderRadius: 4, backgroundColor: c.elevated }} />
        <View style={{ height: 12, width: "50%", borderRadius: 4, backgroundColor: c.elevated }} />
      </View>
    </View>)}
  </View>;
}

export const st = themed(() => ({
  top: { flexDirection: "row", alignItems: "center", gap: 2, marginBottom: 16 },
  topTitle: { flex: 1, minWidth: 0, color: c.text, fontSize: 32, fontWeight: "900", letterSpacing: -1 },
  icon: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center" },
  search: { height: 46, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 14, borderRadius: 12, backgroundColor: c.elevated, marginBottom: 16 },
  tiles: { flexDirection: "row", flexWrap: "wrap", gap: 12, marginBottom: 20 },
  tile: { height: 76, borderRadius: 16, overflow: "hidden", padding: 14, justifyContent: "flex-end" },
  tileGlyph: { position: "absolute", right: -10, top: -8, transform: [{ rotate: "-12deg" }] },
  tileTitle: { color: "#fff", fontSize: 16, fontWeight: "800", letterSpacing: -0.3 },
  tileDetail: { color: "rgba(255,255,255,0.85)", fontSize: 13, fontWeight: "600", marginTop: 1 },
  bleed: { marginHorizontal: -20, flexGrow: 0 },
  filters: { gap: 8, paddingHorizontal: 20 },
  filter: { minHeight: 36, paddingHorizontal: 16, borderRadius: 18, justifyContent: "center", backgroundColor: c.elevated },
  filterText: { color: c.text, fontSize: 14, fontWeight: "600" },
  tools: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", marginTop: 8, marginBottom: 4, marginRight: -10 },
  sort: { flexDirection: "row", alignItems: "center", gap: 8, minHeight: 44 },
  sortText: { color: c.text, fontSize: 14, fontWeight: "700" },
  page: { paddingHorizontal: 20, paddingTop: 16, paddingBottom: 32 },
  pill: { minHeight: 44, paddingHorizontal: 16, borderRadius: 22, alignItems: "center", justifyContent: "center", backgroundColor: c.elevated },
  pillText: { color: c.text, fontSize: 14, fontWeight: "700" },
  searchInput: { flex: 1, minWidth: 0, color: c.text, fontSize: 14, paddingVertical: 0, outlineStyle: "none" } as object,
  error: { color: c.danger, fontSize: 14, marginBottom: 16 },
  grid: { flexDirection: "row", flexWrap: "wrap", gap: 12, marginBottom: 12 },
  list: { gap: 4, marginBottom: 4 },
  cardGrid: { padding: 8, borderRadius: 16, gap: 8 },
  cardRow: { flexDirection: "row", alignItems: "center", gap: 14, paddingVertical: 8, borderRadius: 12 },
  cover: { borderRadius: 12, overflow: "hidden", alignItems: "center", justifyContent: "center", backgroundColor: c.elevated,
    shadowColor: "#000", shadowOpacity: 0.28, shadowRadius: 16, shadowOffset: { width: 0, height: 12 } },
  name: { color: c.text, fontSize: 14, fontWeight: "600" },
  sub: { color: c.muted, fontSize: 12, marginTop: 2 },
  subRow: { flexDirection: "row", alignItems: "center", gap: 4 },
  more: { position: "absolute", width: 36, height: 36, borderRadius: 18, alignItems: "center", justifyContent: "center" },
  empty: { alignItems: "center", gap: 12, borderRadius: 24, borderWidth: 1, borderStyle: "dashed", borderColor: "rgba(66,78,80,0.6)", paddingVertical: 64, paddingHorizontal: 24 },
  emptyTitle: { color: c.text, fontSize: 16, fontWeight: "600", textAlign: "center" },
  emptyText: { color: c.muted, fontSize: 14, textAlign: "center", maxWidth: 320 },
}));
