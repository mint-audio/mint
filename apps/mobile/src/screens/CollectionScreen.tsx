import { confirm, message, Failure, useChanges, useResource } from "../features/library/hooks";
import { s } from "../features/library/styles";
import React, { memo, useCallback, useContext, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { ActivityIndicator, Alert, FlatList, Pressable, Share, View } from "react-native";
import { Switch } from "../ui/switch";
import { Text } from "../ui/text";
import { useFocusEffect } from "@react-navigation/native";
import Ionicons from "@expo/vector-icons/Ionicons";
import type { Client, ScreenProps, Track } from "../types";
import { Art, ArtistLine, Button, Chip, Field, IconButton, SearchPill } from "../ui/primitives";
import { colors as c } from "../ui/theme";
import { sameRow, TrackRow } from "../ui/rows";
import { ActionIcon, CollectionHeader, MoreGlyph } from "../ui/headers";
import { LIKED_COLORS } from "@mint/client/home";
import { coverUrls, plural, songSort, songSorts } from "@mint/client/library";
import { bestOf, pluginResults, pluginSearchPath } from "@mint/client/plugins";
import { allBlocked, playlistBlockDone, playlistBlockPath, type Blocks } from "@mint/client/taste";
import { accessChoices, canEditPlaylist, linkAccess, memberAccess, playlistJoinPath } from "@mint/client/playlists";
import { landing, moved } from "@mint/client/reorder";
import { DragHandle, ReorderList } from "../ui/reorder";
import { Sheet, SheetRow, useSheet } from "../ui/sheets";
import { playDays, playTime, removePlaysLabel } from "@mint/client/history";
import { shuffleSongs } from "@mint/client/queue";
import { useWash } from "../ui/wash";
import { providerSong, searchPath, type CatalogResults, type Item, type Song } from "../features/discover/data";
import { useSources } from "../features/sources";
import { importSong, useImportStore } from "../features/catalog/imports";
import { usePage } from "../hooks/useRequest";
import { usePageScroll } from "../ui/pageHeader";
import type { List } from "../features/library/downloads";
import { PlaylistForm } from "../features/library/controls";
import { JamContext } from "../features/social/jam";
import type { NativePlayer } from "../features/player/engine";
import { playlistKind } from "@mint/client/profiles";
import { keptOrder, isEnhanced, mixEntries } from "@mint/client/enhance";
import { EnhancePanel, useEnhance } from "../features/library/enhance";
import { aboutPlaylist, PlaylistMenu } from "../features/library/PlaylistMenu";
import { InviteByName } from "../features/social/people";
import { addSongs, loadPages, mergePages, music, playlistPath, playlists, savedPage, type Detail, type Page, type Row } from "../features/library/data";

/** Loads a list page by page. Its songs stay while the same list comes in another order. */
export function usePages(client: Client, path: string, revision: number) {
  const list = path.split("?sort=")[0];
  const [page, setPage] = useState(() => savedPage(client, path));
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const version = useRef(0);
  const pending = useRef(false);
  const depth = useRef(0);
  async function load(previous?: Page, until = 0) {
    if (!path || (previous && (previous.next === null || previous.path !== path || pending.current))) return;
    const ticket = ++version.current;
    pending.current = true;
    setLoading(true);
    setError("");
    try {
      const first = previous?.next ?? 0;
      const chunks = await loadPages(client, path, first, Math.max(first, until), () => version.current !== ticket);
      if (version.current !== ticket) return;
      const result = { ...mergePages(previous ? [previous, ...chunks] : chunks), path };
      depth.current = first + chunks.length - 1;
      setPage(result);
      return result;
    } catch (e) {
      if (version.current !== ticket) return;
      setError(message(e));
      // Without a connection the saved list would have come back, so this one is gone or no longer theirs.
      setPage(old => old?.saved ? undefined : old);
    } finally {
      if (version.current === ticket) { pending.current = false; setLoading(false); }
    }
  }
  useEffect(() => {
    setError("");
    depth.current = 0;
  }, [path, client]);
  useEffect(() => setPage(old => old?.saved && old.path === path ? old : savedPage(client, path)), [list, client]);
  useEffect(() => {
    if (path) void load(undefined, depth.current);
    return () => { version.current++; pending.current = false; };
  }, [path, client, revision]);
  return { page, error, loading, load };
}

/** Finds any song for a playlist: the library first, then everything else Mint can add. One tap adds it. */
export function SongSearch({ client, offline, add, player, initial = "" }: {
  client: Client; offline: boolean; add(trackId: string): Promise<void>; initial?: string;
  /** With a player, tapping a cover plays the song first. */
  player?: ScreenProps["player"];
}) {
  const store = useImportStore();
  const [query, setQuery] = useState(initial);
  const [needle, setNeedle] = useState(initial);
  const [states, setStates] = useState<Record<string, "adding" | "added" | "failed">>({});
  const text = query.trim().replace(/\s+/g, " ");
  useEffect(() => {
    const timer = setTimeout(() => setNeedle(text), 300);
    return () => clearTimeout(timer);
  }, [text]);
  const local = usePages(client, `${music}/library?q=${encodeURIComponent(needle)}`, 0);
  const wide = !!store && !offline && needle.length > 1;
  const { catalog, plugins } = useSources(), own = plugins.some(({ search }) => search.includes("song"));
  const known = usePage<CatalogResults>(client, wide && catalog ? searchPath(needle, "song") : "", true);
  const extra = usePage<unknown>(client, wide && own ? pluginSearchPath(needle, "song") : "", true);
  const asked = [...(wide && catalog ? [known] : []), ...(wide && own ? [extra] : [])], failed = asked.filter(page => page.failed);
  // With more results below, only the best library matches; without them, the whole library pages on.
  const more = asked.length > failed.length;
  const songs = useMemo(() => {
    const name = (song: { title: string; artist: string }) => `${song.title}\0${song.artist}`.toLowerCase();
    const mine = (local.page?.rows ?? []).slice(0, more ? 8 : undefined).map(({ track }) => ({ key: track.id, song: track as Song, trackId: track.id }));
    const ids = new Set(mine.map(item => item.trackId)), names = new Set(mine.map(item => name(item.song)));
    const rest = bestOf<Item>(known.data?.results ?? [], pluginResults(extra.data).results, 20).map(item => providerSong(item, { query: needle }))
      .filter(song => song.context && !ids.has(song.listed?.trackId ?? "") && !names.has(name(song)));
    return [...mine, ...rest.map(song => ({ key: song.videoId!, song, trackId: undefined }))];
  }, [local.page, known.data, extra.data, more, needle]);
  async function pick({ key, song, trackId }: typeof songs[number]) {
    const mark = (state: "adding" | "added" | "failed") => setStates(all => ({ ...all, [key]: state }));
    mark("adding");
    try {
      await add(trackId ?? await store!.ensureTrack(importSong(song), song.context!));
      mark("added");
    } catch { mark("failed"); }
  }
  const settled = needle === text;
  const loading = !settled || local.loading || asked.some(page => !page.data && !page.failed);
  return <FlatList contentContainerStyle={s.list} keyboardShouldPersistTaps="handled"
    data={settled ? songs : []} keyExtractor={item => item.key} extraData={states}
    ListHeaderComponent={<Field label="Search for songs" value={query} max={100} change={setQuery} />}
    renderItem={({ item }) => {
      const { song, key } = item, state = states[key];
      return <Pressable accessibilityRole="button" style={s.cell} disabled={state === "adding"} onPress={() => void pick(item)}
        accessibilityLabel={`${state === "failed" ? "Try again to add" : "Add"} ${song.title} by ${song.artist}${state === "added" ? " again" : ""}`}
        accessibilityState={{ busy: state === "adding", disabled: state === "adding" }}>
        {player ? <Pressable accessibilityRole="button" accessibilityLabel={`Play ${song.title} by ${song.artist}`} style={{ justifyContent: "center" }}
          onPress={() => item.trackId ? player.play([song as Track]) : store?.play([importSong(song)], 0, song.context!)}>
          <Art uri={client.url(song.thumb)} size={48} />
          <View style={{ position: "absolute", alignSelf: "center", borderRadius: 14, padding: 5, backgroundColor: "rgba(0,0,0,0.6)" }}><Ionicons name="play" color="#fff" size={18} /></View>
        </Pressable> : <Art uri={client.url(song.thumb)} size={48} />}
        <View style={s.grow}>
          <Text style={s.name} numberOfLines={1}>{song.title}</Text>
          <ArtistLine explicit={state !== "failed" && song.explicit} style={state === "failed" ? s.error : s.muted}>{state === "failed" ? "Couldn't add. Tap to try again." : song.artist}</ArtistLine>
        </View>
        {state === "adding" ? <ActivityIndicator color={c.mint} />
          : <Ionicons name={state === "added" ? "checkmark-circle" : state === "failed" ? "refresh" : "add-circle-outline"} color={c.mint} size={25} />}
      </Pressable>;
    }}
    ListEmptyComponent={loading || local.error || failed.length ? null : <Text style={s.muted}>No songs found.</Text>}
    ListFooterComponent={loading ? <ActivityIndicator color={c.mint} />
      : <Failure error={local.error || (failed.length ? "Some songs couldn't load." : "")}
        retry={() => { if (local.error) void local.load(local.page); failed.forEach(page => page.retry()); }} />}
    onEndReached={() => { if (!more && local.page && !local.error) void local.load(local.page); }} />;
}

/** A playlist's songs to drag into order or take out. Each change is saved as it is made, one after the other. */
export function OrderSongs({ client, detail, rows: first, notify, changed, failed, close }: {
  client: Client; detail: Detail; rows: Row[]; notify(text: string): void; changed(): void; /** Shows the list as the server has it. */ failed(): void; close(): void;
}) {
  const [rows, setRows] = useState(first);
  const keys = useMemo(() => rows.map(row => row.key), [rows]);
  const saves = useRef({ revision: detail.revision, last: Promise.resolve(), broken: false });
  function save(body: object) {
    changed();
    const queue = saves.current;
    queue.last = queue.last.then(async () => {
      if (queue.broken) return;
      try { queue.revision = (await client.request<{ revision: number }>(playlistPath(detail.id), "PATCH", { ...body, revision: queue.revision })).revision; }
      catch (reason) { queue.broken = true; notify(message(reason)); close(); failed(); }
    });
  }
  function move(from: number, to: number) {
    const place = landing(keys, from, to);
    if (!place) return;
    setRows(moved(rows, from, to));
    save({ action: "move", entryId: keys[from], [place.after ? "after" : "before"]: place.neighbor });
  }
  return <View style={s.grow}>
    <View style={[s.row, { padding: 16 }]}>
      <Text style={[s.heading, s.grow]}>Reorder songs</Text>
      <Button label="Done" onPress={() => void saves.current.last.then(() => { if (!saves.current.broken) close(); })} />
    </View>
    <ReorderList data={rows} keys={keys} row={60} onMove={move} style={s.grow} contentContainerStyle={s.list}
      empty={<Text style={s.muted}>No songs in this playlist yet.</Text>}
      render={({ key, track }, index) => <View style={[s.row, { height: 60 }]}>
        <Art uri={client.url(track.thumb)} size={44} />
        <View style={s.grow}>
          <Text style={s.name} numberOfLines={1}>{track.title}</Text>
          <ArtistLine explicit={track.explicit} style={s.muted}>{track.artist}</ArtistLine>
        </View>
        <IconButton name="trash-outline" color={c.danger} label={`Remove ${track.title}`} onPress={() => confirm("Remove from playlist?", track.title, "Remove", () => {
          setRows(all => all.filter(row => row.key !== key));
          save({ action: "remove", entryId: key });
        })} />
        <DragHandle index={index} label={`Move ${track.title}`} />
      </View>} />
  </View>;
}

export type Change = ReturnType<typeof useChanges>["change"];

/** The playlist's link: off, to listen or to edit. */
function ShareLink({ detail, server, busy, change }: { detail: Detail; server: string; busy: boolean; change: Change }) {
  const { share, revision } = detail;
  if (share === undefined) return null;
  const access = linkAccess(share);
  return <View style={s.panel}>
    <Text style={s.heading}>Share with a link</Text>
    <View style={s.wrap}>{accessChoices.map(({ id, label }) => <Chip key={id} label={label} active={access === id}
      onPress={() => { if (access !== id && !busy) void change(playlistPath(detail.id), "PATCH", { action: "share", access: id, revision }); }} />)}</View>
    <Text style={s.muted}>{accessChoices.find(choice => choice.id === access)!.hint}</Text>
    {share && <Button label="Send link" primary onPress={() => {
      void Share.share({ message: `${detail.title}\n${server}${playlistJoinPath(share.code)}` }).catch(() => Alert.alert("Couldn’t share the link."));
    }} />}
  </View>;
}

export function Members({ detail, client, busy, change, refresh }: { detail: Detail; client: Client; busy: boolean; change: Change; refresh(): void }) {
  const owner = detail.role === "owner";
  const path = playlistPath(detail.id);
  const revision = detail.revision;
  return <FlatList contentContainerStyle={s.list} keyboardShouldPersistTaps="handled"
    data={owner ? detail.collaborators : detail.members.map(person => ({ ...person, accepted: true }))}
    keyExtractor={person => person.userId}
    ListHeaderComponent={<View style={s.section}>
      <Text style={s.heading}>Shared by {detail.ownerName}</Text>
      {owner && <>
        <ShareLink detail={detail} server={client.server} busy={busy} change={change} />
        <InviteByName kind="playlist" id={detail.id} inside={detail.collaborators} ask={async person => {
          await client.request(path, "PATCH", { action: "invite", revision, ...person });
          refresh();
        }} />
      </>}
    </View>}
    renderItem={({ item }) => <View style={s.cell}>
      <View style={s.grow}>
        <Text style={s.name}>{item.name}</Text>
        <Text style={s.muted}>{memberAccess(item)}</Text>
      </View>
      {owner && item.accepted && item.canEdit !== undefined && <Button label={item.canEdit ? "Only listen" : "Let edit"} disabled={busy}
        onPress={() => change(path, "PATCH", { action: "role", revision, userId: item.userId, access: item.canEdit ? "listen" : "edit" })} />}
      {owner && <Button label="Remove" disabled={busy} onPress={() => confirm(`Remove ${item.name}?`,
        "They will lose access to this playlist.", "Remove",
        () => change(path, "PATCH", { action: "revoke", revision, userId: item.userId }))} />}
    </View>} />;
}

export function HistoryControls({ client, revision, busy, change, refresh }: {
  client: Client; revision: number; busy: boolean; change: Change; refresh(): void;
}) {
  const path = `${music}/preferences`;
  const { data, error, loading } = useResource<{ privateSession: boolean }>(client, path, revision);
  return <View style={s.panel}>
    <View style={s.row}>
      <View style={s.grow}>
        <Text style={s.name}>Private session</Text>
        <Text style={s.muted}>Pause listening history on your account.</Text>
      </View>
      {data && <Switch accessibilityLabel="Private session" disabled={busy || loading} trackColor={{ true: c.mint }}
        value={data.privateSession} onValueChange={privateSession => change(path, "PATCH", { privateSession })} />}
    </View>
    <Failure error={error} retry={refresh} />
    <Button label="Clear listening history" disabled={busy}
      onPress={() => confirm("Clear all plays?", "This permanently removes your listening history.", "Clear",
        () => change(`${music}/history`, "DELETE"))} />
  </View>;
}

/** What a row can do. Read at the moment of the tap, so rows needn't be redrawn to keep it current. */
type Taps = { play(item: Row): void; forget(ids: string[]): void; keep(item: Row): void; hide(item: Row): void };

const SongCell = memo(function SongCell({ item, first, day, adds, screen, taps }: {
  item: Row; first: boolean; /** A suggestion can be added to the playlist. */ adds: boolean; /** Starts a new day in the history. */ day?: string; screen: ScreenProps; taps: RefObject<Taps | undefined>;
}) {
  const { track, note, ids } = item, suggested = isEnhanced(item.key);
  return <View>
    {day && <Text accessibilityRole="header" style={[s.heading, { marginTop: first ? 4 : 20, marginBottom: 4 }]}>{day}</Text>}
    <View style={s.row}><View style={s.grow}><TrackRow track={track} screen={screen} note={suggested ? "Enhanced" : note} disabled={!item.playable} swipe onPress={() => taps.current?.play(item)}
      remove={suggested ? { label: "Remove from Enhance", run: () => taps.current?.hide(item) } : ids && { label: removePlaysLabel(ids.length), run: () => taps.current?.forget(ids) }} /></View>
      {suggested && adds && <IconButton name="add-circle-outline" color={c.mint} label={`Add ${track.title} to this playlist`} onPress={() => taps.current?.keep(item)} />}</View>
    {!item.playable && <Text style={s.muted}>Not ready to play</Text>}
  </View>;
}, (a, b) => a.item === b.item && a.first === b.first && a.day === b.day && a.adds === b.adds && sameRow(a.screen, b.screen, a.item.track.id));

export function Songs(screen: ScreenProps) {
  const { client, route, player, notify, go, back } = screen;
  const jam = useContext(JamContext)?.jam;
  const history = route.kind === "history";
  const path = route.kind === "playlist" ? playlistPath(route.id!) : `${music}/${route.kind}`;
  const { change, busy, refresh, revision } = useChanges(screen);
  const likes = route.kind === "likes", sortKey = `songSort:${route.id ?? route.kind}`;
  const [sort, setSort] = useState(() => history ? "" : songSort(likes, client.read(sortKey)));
  const listPath = sort ? `${path}?sort=${sort}` : path;
  const { page, load, error, loading } = usePages(client, listPath, revision);
  const current = page?.path === listPath;
  function arrange(next: typeof sort) {
    setSort(next);
    client.write(sortKey, next || undefined);
  }
  // Without a connection, or with an older server, the list still shows in its usual order.
  useEffect(() => {
    if (!error || !sort || current) return;
    setSort("");
    notify("This list can't be sorted right now.");
  }, [error, sort, current]);
  const sheet = useSheet();
  // The library's menu opens a playlist at what was chosen there.
  const [panel, setPanel] = useState(route.page === "enhance" ? "" : route.page ?? "");
  const [query, setQuery] = useState("");
  const close = () => setPanel("");
  // While songs are added or put in order the list itself stays as it is, and reloads once after Done.
  const adding = panel === "add" || panel === "order";
  // Songs go in one at a time, in the order they were tapped.
  const appends = useRef<Promise<unknown>>(Promise.resolve());
  const list = useRef({ adding, stale: false, waiting: false });
  list.current.adding = adding;
  list.current.waiting = !!page?.rows.some(r => !r.playable);
  function reload() {
    list.current.stale = false;
    refresh();
  }
  async function append(trackId: string) {
    const job = appends.current.then(() => addSongs(client, route.id!, [trackId]));
    appends.current = job.catch(() => {});
    try { await job; }
    catch (reason) { notify(message(reason)); throw reason; }
    if (list.current.adding) list.current.stale = true;
    else reload();
  }
  useEffect(() => { if (!adding && list.current.stale) reload(); }, [adding]);
  // A song that was still being added to Mint becomes playable here without a pull to refresh.
  const store = useImportStore();
  useEffect(() => {
    if (!store) return;
    let active = store.getSnapshot().active;
    return store.subscribe(() => {
      const before = active;
      active = store.getSnapshot().active;
      if (active < before && list.current.waiting && !list.current.adding) refresh();
    });
  }, [store, refresh]);
  const detail = page?.detail;
  const firstArt = page?.rows[0]?.track.thumb;
  // An older server sends no covers, so its playlists show their first song.
  const artwork = detail && coverUrls({ ...detail, artworkUrls: detail.artworkUrls ?? (firstArt ? [firstArt] : []) });
  const covers = artwork?.map(url => client.url(url)!);
  const cover = covers?.[0];
  useWash(route.kind === "likes" ? { colors: [LIKED_COLORS[0], LIKED_COLORS[1], LIKED_COLORS[0]] } : { uri: cover });
  const kept: List = detail ? { kind: "playlist", id: detail.id, title: detail.title, thumb: artwork?.[0] } : { kind: "likes", title: "Liked Songs" };
  // Songs added or changed elsewhere show up here first, so a downloaded list catches up now.
  useEffect(() => {
    if (page && !history) screen.lists.refresh(kept);
  }, [history, detail?.revision, page?.total, artwork?.[0]]);
  const owner = detail?.role === "owner", canEdit = !!detail && canEditPlaylist(detail);
  const locked = busy || loading;
  const scroll = usePageScroll();
  const [likedAtOpen] = useState(screen.liked);
  const listed = useCallback((entries: Row[]): Row[] => {
    if (history) return playDays(entries, ({ event, track }) => ({ id: event!.id, trackId: track.id, createdAt: event!.createdAt }))
      .flatMap(({ label, rows }) => rows.map(({ play, at, ids }) => ({ ...play, day: label, note: playTime(at, ids.length), ids })));
    if (route.kind !== "likes") return entries;
    // Offline likes may not yet be represented in the last cached server page.
    const known = new Set(entries.map(r => r.track.id));
    const pending = client.read<Record<string, boolean>>("pendingLikes") ?? {};
    const cached = screen.downloads
      .filter(t => !known.has(t.id) && (pending[t.id] || (screen.offline && screen.liked.has(t.id))))
      .map(track => ({ key: track.id, playable: true, track }));
    return [...cached, ...entries.filter(({ track }) => screen.liked.has(track.id) ||
      (!screen.offline && !likedAtOpen.has(track.id) && pending[track.id] !== false))];
  }, [route.kind, client, screen.downloads, screen.offline, screen.liked, likedAtOpen]);
  const whollyHere = !history && !!page && page.next === null;
  const enhance = useEnhance(client, detail && !detail.rules ? detail.id : "", useMemo(() => page?.rows.map(r => r.track) ?? [], [page]), whollyHere);
  const suggested = enhance.picks, suggestedKey = suggested.map(({ track }) => track.id).join();
  /** The songs of a page as shown and played: liked, matching the search, and playable right now. */
  const choose = useCallback((from: Page | undefined, text: string) => {
    const own = listed(from?.rows ?? []), songs: Row[] = suggested.length ? mixEntries(own, suggested).map(row => "playable" in row ? row : { key: row.key, track: row.track, playable: true }) : own;
    const needle = text.trim().toLowerCase();
    const rows = needle ? songs.filter(({ track: t }) => `${t.artist} ${t.title} ${t.album ?? ""}`.toLowerCase().includes(needle)) : songs;
    const available = screen.offline ? new Set(screen.downloads.map(t => t.id)) : null;
    return { songs, rows, playable: rows.filter(r => r.playable && (!available || available.has(r.track.id))) };
  }, [listed, suggestedKey, screen.offline, screen.downloads]);
  const { songs, rows, playable } = useMemo(() => choose(page, query), [choose, page, query]);
  // History is endless, so it plays and searches what is loaded.
  const partial = !history && !!page && page.next !== null;
  const filling = useRef<Promise<Page | undefined>>(undefined);
  // A refresh replaces a load in progress, so the next fill must start again.
  useEffect(() => { filling.current = undefined; }, [revision, listPath]);
  function fill() {
    if (filling.current) return filling.current;
    const job = load(undefined, Infinity).finally(() => { if (filling.current === job) filling.current = undefined; });
    return filling.current = job;
  }
  const [waiting, setWaiting] = useState(false);
  async function whole() {
    if (!partial) return page;
    setWaiting(true);
    try {
      const before = latest.current.revision, result = await fill();
      return result || before === latest.current.revision ? result : await fill();
    } finally { setWaiting(false); }
  }
  const ordering = panel === "order";
  const taps = useRef<Taps>(undefined);
  useEffect(() => { if ((query.trim() || ordering || enhance.on) && partial && !error) void fill(); }, [query, ordering, enhance.on, partial, page, error]);
  const asked = useRef(route.page === "enhance");
  useEffect(() => { if (asked.current && detail) { asked.current = false; if (!enhance.on) enhance.set(true); } }, [detail?.id]);
  // A press may wait for songs; by then the player, likes or connection can have changed.
  const latest = useRef({ choose, screen, revision: "" });
  latest.current = { choose, screen, revision: `${revision}:${listPath}` };
  const press = useRef(0);
  // Opening another page or tab drops a waiting press, so it can't replace what is played there.
  useFocusEffect(useCallback(() => () => { press.current++; }, []));
  const patch = (body: object, done?: () => void) => change(path, "PATCH", { revision: detail?.revision, ...body }, done);
  const play = async (selected?: Row, shuffle = false) => {
    const ticket = ++press.current;
    if (selected && !playable.includes(selected)) return notify(screen.offline ? "Choose a downloaded song." : "This song isn't ready to play.");
    // The music starts with the songs that are here, and the rest of the list joins behind them.
    if (partial && playable.length && !screen.offline && !(player as NativePlayer).device && !jam) {
      const here = playable.map(r => r.track), queue = shuffle ? shuffleSongs(here) : here;
      const rest = whole().then(result => {
        if (!result && ticket === press.current) notify(`Playing the first ${here.length} songs. The rest couldn't load.`);
        const all = result && latest.current.choose(result, query).playable.map(r => r.track);
        return all && shuffle ? [queue[0], ...shuffleSongs(all.filter(track => track.id !== queue[0].id))] : all;
      });
      return player.play(queue, selected ? playable.indexOf(selected) : 0, 0, undefined, rest);
    }
    if (selected && partial && !screen.offline) notify("Loading songs…");
    const result = await whole();
    if (ticket !== press.current) return;
    const { choose, screen: now } = latest.current;
    const list = choose(result ?? page, query).playable;
    const index = selected ? list.findIndex(r => r.key === selected.key) : 0;
    if (!list[index]) return notify(selected ? "This song isn't in the list any more." : "No playable songs yet.");
    const tracks = list.map(r => r.track);
    now.player.play(shuffle ? shuffleSongs(tracks) : tracks, selected && index);
    if (!result && !now.offline) notify(`Playing the first ${tracks.length} songs. The rest couldn't load.`);
  };
  if (ordering) {
    if (detail && current && !partial) return <OrderSongs key={detail.revision} client={client} detail={detail} rows={page.rows} notify={notify}
      changed={() => { list.current.stale = true; }} failed={reload} close={close} />;
    return <View style={[s.grow, { padding: 16, gap: 16 }]}>
      <Button label="Cancel" onPress={close} />
      {error ? <Failure error={error} retry={refresh} /> : <ActivityIndicator color={c.mint} />}
    </View>;
  }
  const prefs = `${music}/preferences`;
  const isKeptOut = () => !!page && allBlocked(client.read<Blocks>(`get:${prefs}`) ?? {}, page.rows.map(r => r.track.id));
  const keepOut = (keptOut: boolean) => change(playlistBlockPath(route.id!), keptOut ? "DELETE" : "PUT", undefined, () => {
    notify(playlistBlockDone(!keptOut));
    void client.request(prefs).then(refresh, () => {});
  });
  if (detail && (panel === "members" || panel === "add")) {
    return <View style={s.grow}>
      <View style={[s.row, { padding: 16 }]}>
        <Text style={[s.heading, s.grow]}>{panel === "add" ? "Add songs" : owner ? "Share" : "People"}</Text>
        <Button label="Done" onPress={close} />
      </View>
      <Failure error={error} retry={refresh} />
      {panel === "members" ? <Members detail={detail} client={client} busy={locked} change={change} refresh={refresh} />
        : <SongSearch client={client} offline={screen.offline} add={append} />}
    </View>;
  }
  /** Adds suggestions for good, each where it was shown. */
  const keep = async (trackIds: string[]) => {
    const before = new Set(page!.rows.map(r => r.key)), shown = choose(page, "").rows;
    try {
      await addSongs(client, route.id!, trackIds);
      enhance.drop(trackIds, false);
      const { rows: now, detail: fresh } = mergePages(await loadPages(client, path));
      // In another order the list says nothing about where a song belongs.
      const order = sort ? null : keptOrder(shown, before, now.map(r => ({ entryId: r.key, trackId: r.track.id })));
      if (order) await client.request(path, "PATCH", { action: "reorder", entryIds: order, revision: fresh!.revision }).catch(() => {});
      notify(trackIds.length === 1 ? "Added to this playlist" : `Added ${trackIds.length} songs`);
    } catch (reason) { notify(message(reason)); }
    refresh();
  };
  const openMenu = () => {
    const keptOut = isKeptOut(), songs = async () => {
      const all = await whole();
      if (!all) throw new Error("The songs couldn't load. Try again.");
      return listed(all.rows).map(row => row.track.id);
    };
    sheet(close => <PlaylistMenu screen={screen} about={detail ? { ...aboutPlaylist(detail), enhanced: enhance.on, keptOut } : { liked: true }} title={kept.title} list={kept} songs={songs} refresh={refresh} gone={back} close={close}
      acts={{ enhance: () => enhance.set(!enhance.on), add: () => setPanel("add"), order: () => { setQuery(""); arrange(""); setPanel("order"); }, edit: () => setPanel("edit"), rules: () => setPanel("edit"),
        share: () => setPanel("members"), ...(page?.rows.length ? { keepOut: () => void keepOut(keptOut) } : {}) }} />);
  };
  taps.current = { keep: item => void keep([item.track.id]), hide: item => enhance.drop([item.track.id], true), play: item => void play(item), forget: ids => void change(ids.map(id => `${path}/${id}`), "DELETE") };
  return <FlatList {...scroll} contentContainerStyle={s.list} data={rows} keyboardShouldPersistTaps="handled"
    keyExtractor={item => item.key} windowSize={9}
    renderItem={({ item, index }) => <SongCell item={item} first={!index} day={item.day !== rows[index - 1]?.day ? item.day : undefined} adds={canEdit} screen={screen} taps={taps} />} refreshing={loading && !current} onRefresh={refresh}
    onEndReached={() => { if (page && !error) void load(page); }}
    ListHeaderComponent={<View style={s.section}>
      {history ? <HistoryControls {...{ client, revision, busy, change, refresh }} /> :
        page && <CollectionHeader liked={!detail} uris={covers} title={detail?.title ?? "Liked Songs"} byline={detail ? detail.ownerName : "Your favorites"} onByline={detail?.saved === undefined ? undefined : () => go({ kind: "member", id: detail.ownerId, title: detail.ownerName })}
          meta={`${detail ? playlistKind(detail) : "Playlist"} · ${plural(route.kind === "likes" && page.next === null ? songs.length : page.total ?? 0, "song")}${detail ? ` · ${Math.round(detail.durationTotal / 60)} min` : ""}`}
          description={detail?.description} disabled={!playable.length && !partial} loading={waiting} onPlay={() => play()} onShuffle={() => play(undefined, true)}>
          <ActionIcon label={`More options for ${kept.title}`} onPress={openMenu}><MoreGlyph /></ActionIcon>
        </CollectionHeader>}
      {detail && enhance.on && <EnhancePanel enhance={enhance} canEdit={canEdit} busy={locked} keep={() => void keep(suggested.map(({ track }) => track.id))} />}
      {detail && canEdit && panel === "edit" && <PlaylistForm key={detail.revision} initial={detail} busy={locked} close={close} save={body => patch({ action: "update", ...body }, close)} />}
      {!!songs.length && <>
        {history && <View style={s.wrap}>
          <Button primary label="Play" disabled={!playable.length} onPress={() => play()} />
          <Button label="Shuffle" disabled={!playable.length} onPress={() => play(undefined, true)} />
        </View>}
        <View style={s.row}>
          <View style={s.grow}><SearchPill value={query} onChange={setQuery}
            placeholder={!history || page?.next == null ? `Search in ${detail?.title ?? (history ? "history" : "Liked Songs")}` : "Search loaded songs"} /></View>
          {!history && !detail?.rules && <IconButton name="swap-vertical" color={c.muted} label={`Sort songs. Now: ${songSorts(likes).find(({ value }) => value === sort)!.label}`}
            onPress={() => sheet(close => <Sheet close={close} title="Sort by">
              {songSorts(likes).map(({ value, label }) => <SheetRow key={value} label={label} active={value === sort} onPress={() => { close(); arrange(value); }}
                icon={<Ionicons name="checkmark" size={22} color={value === sort ? c.mint : "transparent"} />} />)}
            </Sheet>)} />}
        </View>
      </>}
    </View>}
    ListEmptyComponent={!loading && !error && page ? <Text style={s.muted}>{query ? "No matches." :
      history ? "Your recent plays will appear here." : detail?.rules ? "No songs match yet. New ones show up here by themselves." : detail ? "No songs in this playlist yet." : "Tap the heart on a song to save it here."}</Text> : null}
    ListFooterComponent={loading ? <ActivityIndicator color={c.mint} /> : error ? <Failure error={error} retry={refresh} />
      : page && page.next !== null ? <Button label="Load more" onPress={() => load(page)} /> : null} />;
}
