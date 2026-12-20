import { useRoom } from "../../hooks/useRoom";
import { s } from "../../ui/theme";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { FlatList, View } from "react-native";
import { Text } from "../../ui/text";
import type { ScreenProps, Track } from "../../types";
import { importSong, useImports, useImportStore } from "../catalog/imports";
import { songStatus, type ImportSong } from "../../services/catalog";
import { Button } from "../../ui/primitives";
import { colors } from "../../ui/theme";
import { rowColumns, Shelf } from "../../ui/cards";
import { Check, Plus, UserPlus } from "../../ui/icons";
import { headerStyles, Pill } from "../../ui/headers";
import { LikeButton } from "../../ui/likeButton";
import { encode, follows, type Follow, type Song } from "./data";
import { shuffleSongs } from "@mint/client/queue";
import { Props } from "../../ui/cards";
import { SongRow } from "../../ui/rows";
import { usePage } from "../../hooks/useRequest";
import { usePageScroll } from "../../ui/pageHeader";
import { useReduceMotion } from "../../hooks/useReduceMotion";

export function Play({ screen, tracks }: Props & { tracks: Track[] }) {
  if (!tracks.length) return null;
  return <View style={s.actions}>
    <Button label={`Play · ${tracks.length}`} primary onPress={() => screen.player.play(tracks)} />
    <Button label="Shuffle" onPress={() => screen.player.play(shuffleSongs(tracks))} />
  </View>;
}

/**
 * Plays a mixed list the way the web does: library songs start at once, catalog songs are added to Mint
 * and start as soon as they are ready. One tap, no "add" step.
 */
export function useSongs(screen: ScreenProps, songs: Song[], albumId?: string, onward = false) {
  const store = useImportStore();
  const snapshot = useImports();
  const imports = useMemo(() => songs.map(importSong), [songs]);
  useEffect(() => { store?.seed(imports); }, [store, imports]);
  const context = (song: ImportSong) => songs[imports.indexOf(song)]?.context ?? { query: song.title };
  const local = songs.flatMap(song => {
    const { library, listed, videoId, context: _context, ...metadata } = song;
    return !videoId && library?.trackId && ["ready", "analyzing"].includes(library.stage) ? [{ ...metadata, id: library.trackId }] : [];
  });
  const rows = songs.map((song, i) => {
    const entry = song.videoId ? snapshot.entries[song.videoId] : undefined;
    const raw = song.videoId ? songStatus(imports[i], entry) : local.some(t => t.id === song.library?.trackId) ? "ready" : "unavailable";
    // Listing state from other members is shown only once this member plays the song, as on the web.
    const status = song.videoId && !snapshot.linked.has(song.videoId) && (raw === "importing" || raw === "preparing") ? "idle" : raw;
    const saved = song.videoId ? screen.downloads.find(t => t.videoId === song.videoId || t.id === song.listed?.trackId) : undefined;
    const track = (entry?.playable as Track | null | undefined) ?? saved ?? local.find(t => t.id === song.library?.trackId);
    return { key: song.videoId || song.library?.trackId || String(i), song, id: entry?.trackId ?? song.listed?.trackId, status, pending: !!song.videoId && snapshot.pendingPlay === song.videoId,
      track: track && song.videoId ? { ...track, videoId: song.videoId, origin: song.origin ?? track.origin, also: song.also ?? track.also } : track };
  });
  // Offline, a list is whatever part of it is on this phone.
  const here = screen.offline ? rows.flatMap(row => row.track && screen.downloads.some(t => t.id === row.track!.id) ? [row.track] : []) : [];
  const playable = screen.offline ? here.length > 0 : songs.some(song => song.context) || local.length > 0;
  const playAt = (i: number) => {
    const song = songs[i];
    if (screen.offline) {
      const index = here.indexOf(rows[i].track!);
      return index < 0 ? screen.notify("Choose a downloaded song.") : screen.player.play(here, index);
    }
    if (song.videoId && store) store.play(imports, i, context, onward);
    else if (rows[i].track) screen.player.play(local, local.indexOf(rows[i].track!));
  };
  const playAll = (shuffle = false) => {
    if (screen.offline) return screen.player.play(shuffle ? shuffleSongs(here) : here);
    if (!store || !songs.some(song => song.videoId)) return screen.player.play(shuffle ? shuffleSongs(local) : local);
    if (albumId && !shuffle) return store.playAlbum(albumId, imports);
    store.playSet(shuffle ? shuffleSongs(songs).map(song => imports[songs.indexOf(song)]) : imports, context);
  };
  return { rows, playAt, playAll, playable };
}

export type PlayAll = (shuffle?: boolean) => void;

/**
 * Any list of songs. `header` may be a function to get Play/Shuffle for a hero; otherwise plain
 * Play and Shuffle buttons sit above the list.
 */
export function Songs({ screen, songs, header, footer, ranked, horizontal, albumId, onward, shared = -1, onPlay, onEnd }: Props & {
  songs: Song[]; header?: ReactNode | ((play: PlayAll, playable: boolean) => ReactNode); footer?: ReactNode;
  ranked?: boolean; horizontal?: boolean; albumId?: string;
  /** Pressing a song plays on through the rest, adding the next few as playback gets near them. */
  onward?: boolean;
  /** The song a link points to: marked, and scrolled to unless the listener is already looking around. */
  shared?: number;
  /** A song was tapped. */ onPlay?(song: Song): void;
  /** The end of the list is near. */ onEnd?(): void;
}) {
  const { rows, playAt, playAll, playable } = useSongs(screen, songs, albumId, onward);
  const scroll = usePageScroll();
  const custom = typeof header === "function";
  const list = useRef<FlatList>(null), touched = useRef(false), still = useReduceMotion();
  useEffect(() => {
    if (shared < 0) return;
    const timer = setTimeout(() => { if (!touched.current) list.current?.scrollToIndex({ index: shared, viewPosition: 0.4, animated: !still }); }, 400);
    return () => clearTimeout(timer);
  }, [shared]);
  return <FlatList ref={list} windowSize={9} {...(horizontal ? {} : scroll)} initialNumToRender={Math.max(10, shared + 5)} onScrollBeginDrag={() => { touched.current = true; }}
    onEndReached={onEnd} onEndReachedThreshold={1.5}
    onScrollToIndexFailed={({ index, averageItemLength }) => list.current?.scrollToOffset({ offset: index * averageItemLength, animated: !still })} horizontal={horizontal} data={rows} showsHorizontalScrollIndicator={false}
    contentContainerStyle={horizontal ? s.rail : s.list} keyboardShouldPersistTaps="handled"
    keyExtractor={(row, i) => `${row.key}:${i}`} ListHeaderComponent={horizontal ? null : <>
      {custom ? header(playAll, playable) : header}
      {!custom && playable && <View style={s.actions}>
        <Button label="Play" primary onPress={() => playAll()} />
        <Button label="Shuffle" onPress={() => playAll(true)} />
      </View>}
    </>} ListFooterComponent={<>{footer}</>}
    renderItem={({ item, index }) => <View style={[s.inline, horizontal ? { width: 308, backgroundColor: colors.surface, borderRadius: 14 } : { paddingHorizontal: 16 }, index === shared && { backgroundColor: "rgba(63,224,160,0.16)" }]}>
      {ranked && <Text style={s.rank}>{index + 1}</Text>}
      <View style={s.grow}><SongRow screen={screen} song={item.song} id={item.id} status={item.status} pending={item.pending} track={item.track} swipe={!horizontal} onPress={() => { onPlay?.(item.song); playAt(index); }} /></View>
    </View>} />;
}

/** A few songs under a list, apart from it, with a small heading: the files of a folder that aren't on its album. */
export function SongsApart({ screen, title, songs }: Props & { title: string; songs: Song[] }) {
  const { rows, playAt } = useSongs(screen, songs);
  if (!rows.length) return null;
  return <View accessibilityLabel={title} style={{ paddingHorizontal: 16, marginTop: 24 }}>
    <Text accessibilityRole="header" style={[s.muted, { fontSize: 13, fontWeight: "600", marginBottom: 4 }]}>{title}</Text>
    {rows.map((row, i) => <SongRow key={`${row.key}:${i}`} screen={screen} song={row.song} id={row.id} status={row.status} pending={row.pending} track={row.track} swipe onPress={() => playAt(i)} />)}
  </View>;
}

/** Home song shelf: rows in columns of three that page sideways, as the web's `layout="rows"` shelf. */
export function SongShelf({ screen, title, subtitle, onShowAll, songs }: Props & {
  title: string; subtitle?: string | null; onShowAll?: () => void; songs: Song[];
}) {
  const { rows, playAt } = useSongs(screen, songs);
  const { width } = useRoom();
  const column = Math.min(width * 0.86, 384);
  const indexed = rows.map((row, i) => ({ ...row, i }));
  return <Shelf title={title} subtitle={subtitle} onShowAll={onShowAll} rows>
    {rowColumns(indexed).map((group, i) => <View key={i} style={{ width: column, gap: 4 }}>
      {group.map(row => <SongRow key={row.key} screen={screen} song={row.song} id={row.id} status={row.status} pending={row.pending} track={row.track} onPress={() => playAt(row.i)} />)}
    </View>)}
  </Shelf>;
}

export function AlbumSave({ screen, id, title, artist, thumb }: Props & {
  id: string; title: string; artist?: string; thumb?: string;
}) {
  const path = "/api/music/albums";
  const page = usePage<{ albums: { id: string }[] }>(screen.client, path);
  const [saved, setSaved] = useState<boolean>();
  const [busy, setBusy] = useState(false);
  const active = saved ?? page.data?.albums.some(album => album.id === id);
  async function toggle() {
    setBusy(true);
    try {
      const result = await screen.client.request<{ saved: boolean }>(`${path}/${encode(id)}`, active ? "DELETE" : "PUT",
        active ? undefined : { title, artist: artist ?? "Various artists", artworkUrl: thumb?.startsWith("https://") ? thumb : undefined });
      setSaved(result.saved);
      screen.notify(result.saved ? "Saved to Your Library" : "Removed from Your Library");
    } catch { screen.notify("Couldn’t update your library."); }
    finally { setBusy(false); }
  }
  return <LikeButton on={!!active} label={active ? `Remove ${title} from Your Library` : `Save ${title} to Your Library`}
    disabled={!page.data || busy || screen.offline} onPress={() => void toggle()} style={[headerStyles.icon, (!page.data || screen.offline) && { opacity: 0.4 }]} />;
}

/** Following keeps up with new releases; "Add everything" also brings in the older ones. */
export function FollowButton({ screen, artist }: Props & { artist: Follow }) {
  const page = usePage<{ artists: Follow[] }>(screen.client, follows);
  const [following, setFollowing] = useState<boolean>();
  const [busy, setBusy] = useState(false);
  const [adding, setAdding] = useState<boolean>();
  const saved = page.data?.artists.find(item => item.id === artist.id);
  const active = following ?? !!saved, everything = adding ?? !!saved?.everything;
  async function save(body?: object) {
    setBusy(true);
    try {
      const response = await screen.client.request<{ following: boolean }>(`${follows}/${encode(artist.id)}`,
        body ? "PUT" : "DELETE", body && { name: artist.name, thumbnailUrl: artist.thumbnailUrl, ...body });
      setFollowing(response.following);
      setAdding(!!body && "everything" in body);
      if (body && "everything" in body) screen.notify(`Adding everything by ${artist.name}. This takes a while.`);
    } catch { screen.notify("Couldn’t update your library."); }
    finally { setBusy(false); }
  }
  if (!page.data) return null;
  return <>
    <Pill label={active ? "Following" : "Follow"} active={active} disabled={busy || screen.offline} onPress={() => save(active ? undefined : {})}
      icon={active ? <Check size={16} color={colors.ink} strokeWidth={2.6} /> : <UserPlus size={16} color={colors.strong} strokeWidth={2.2} />} />
    {active && !everything && <Pill label="Add everything" disabled={busy || screen.offline} onPress={() => save({ everything: true })}
      icon={<Plus size={16} color={colors.strong} strokeWidth={2.2} />} />}
  </>;
}
