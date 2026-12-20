import { useEffect, useMemo, useState, type ReactNode } from "react";
import { ChevronLeft, Heart, Loader2, Play, Plus, Shuffle } from "lucide-react";
import { CollectionHeader, PlaylistByline } from "@/components/app/music-track-list";
import { AlsoMark } from "@/components/ui/primitives";
import { SongTrackList } from "./song-track-list";
import { useToast } from "@/components/ui/toast";
import { shuffled } from "@/lib/browser-catalog";
import { useActionMenu, type ActionMenuItem } from "@/components/app/action-menu";
import { openPlaylistPicker } from "@/components/app/playlist-picker";
import { useBrowserActions } from "@/lib/browser-actions";
import { usePlayer } from "@/components/app/player";
import { goBack } from "@/lib/go-back";
import { shareItem } from "@/lib/share-link";
import { pluginPlaylist, canRadio } from "@mint/client/plugins";
import { albumRef } from "@mint/client/versions";
import { openVersions, useVersionsOffered } from "./song-versions";
import { featureAlbumItems } from "./features/actions";
import { OriginLine } from "@/components/app/song-origin";
import { songAlbumPath } from "@mint/client/links";
import {
  cobaltPlayerItems, importable, loadLibraryAlbumLink, loadAlbum, type YtAlbum, type YtArtistItem,
} from "./catalog-api";
import { albumStore } from "./album-saves";
import { songStatus } from "./import-store";
import { useImports, useImportStore } from "./imports";
import Link from "./link";
import { navigate, useRouter } from "./navigation";
import { ProgressRing, type SongRowSong } from "./song-row";
import { totalDuration } from "./playlist-detail";

export const artistPageHref = (id: string) => `/app/artist/${encodeURIComponent(id)}`;
export const albumPageHref = (id: string) => `/app/album/${encodeURIComponent(id)}`;

export type Loaded<T> = { id: string; value?: T; error?: string } | null;

type Loader<T> = (id: string, signal: AbortSignal) => Promise<T>;

const REMEMBER_MS = 10 * 60_000;
const REMEMBER_ENTRIES = 30;
const remembered = new WeakMap<Loader<unknown>, Map<string, { value: unknown; at: number }>>();

/** Last successful result per loader and id, so reopening a page renders at once while it revalidates. */
export function rememberLoaded<T>(load: Loader<T>, id: string, value: T, now = Date.now()) {
  let entries = remembered.get(load as Loader<unknown>);
  if (!entries) remembered.set(load as Loader<unknown>, entries = new Map());
  entries.delete(id);
  entries.set(id, { value, at: now });
  for (const key of entries.keys()) {
    if (entries.size <= REMEMBER_ENTRIES) break;
    entries.delete(key);
  }
}

export function recallLoaded<T>(load: Loader<T>, id: string, now = Date.now()): { value: T } | null {
  const entry = remembered.get(load as Loader<unknown>)?.get(id);
  return entry && now - entry.at < REMEMBER_MS ? { value: entry.value as T } : null;
}

export function useLoaded<T>(id: string | null, load: Loader<T>, retry: number) {
  const [state, setState] = useState<Loaded<T>>(null);
  useEffect(() => {
    if (!id) return;
    const controller = new AbortController();
    void load(id, controller.signal).then((value) => {
      rememberLoaded(load, id, value);
      if (!controller.signal.aborted) setState({ id, value });
    }).catch((error: unknown) => {
      if (controller.signal.aborted) return;
      // A failed revalidation keeps showing the page it already has.
      const previous = recallLoaded(load, id);
      setState(previous ? { id, value: previous.value } : { id, error: error instanceof Error ? error.message : "This page could not load." });
    });
    return () => controller.abort();
  }, [id, load, retry]);
  return useMemo<Loaded<T>>(() => {
    if (!id) return null;
    if (state?.id === id) return state;
    const previous = recallLoaded(load, id);
    return previous ? { id, value: previous.value } : null;
  }, [id, load, state]);
}

export function BackButton() {
  const router = useRouter();
  return <button type="button" onClick={() => goBack(window.history.length, router, window.history)}
    className="mb-4 inline-flex min-h-11 items-center gap-1 text-sm text-muted hover:text-fg"><ChevronLeft className="size-4" aria-hidden />Back</button>;
}

export function LoadError({ message, onRetry }: { message: string; onRetry: () => void }) {
  return <div role="alert" className="py-12">
    <p className="max-w-prose text-warn">{message}</p>
    <button type="button" onClick={onRetry} className="mt-4 min-h-11 rounded-full bg-elevated px-5 font-semibold hover:bg-hover">Try again</button>
  </div>;
}

export function Skeleton({ round, label }: { round?: boolean; label: string }) {
  return <div aria-busy="true">
    <p role="status" className="sr-only">{label}</p>
    <div className={round ? "artist-hero mb-6" : "collection-hero mb-6"} aria-hidden="true">
      <div className={`${round ? "artist-hero-portrait" : "collection-hero-art"} animate-pulse bg-elevated motion-reduce:animate-none`} />
      <div className="min-w-0 flex-1 space-y-4">
        <div className="h-4 w-20 rounded bg-elevated" />
        <div className="h-12 w-2/3 max-w-md animate-pulse rounded bg-elevated motion-reduce:animate-none" />
      </div>
    </div>
    <div className="space-y-2" aria-hidden="true">{Array.from({ length: 5 }, (_, index) => <div key={index} className="flex items-center gap-3 px-2 py-1.5">
      <div className="size-12 animate-pulse rounded bg-elevated motion-reduce:animate-none" />
      <div className="flex-1 space-y-2"><div className="h-4 w-1/3 rounded bg-elevated" /><div className="h-3 w-1/5 rounded bg-elevated" /></div>
    </div>)}</div>
  </div>;
}

/** The big round Play: plays what's ready now, or adds the first song and starts it as soon as it's ready. */
export function CollectionPlayButton({ label, songs, onPlay }: { label: string; songs: SongRowSong[]; onPlay: () => void }) {
  const snapshot = useImports();
  const player = usePlayer();
  const store = useImportStore();
  const pending = !!snapshot.pendingPlay && songs.some((song) => song.videoId === snapshot.pendingPlay);
  const playable = songs.some((song) => songStatus(song, song.videoId ? snapshot.entries[song.videoId] : null) !== "unavailable");
  return <button type="button" aria-label={pending ? `Preparing ${label}` : `Play ${label}`} aria-busy={pending || undefined}
    disabled={!store || !playable || !player?.ready} onClick={onPlay}
    className="grid size-14 place-items-center rounded-full bg-mint text-mint-ink shadow-floating transition-transform hover:scale-105 hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:cursor-not-allowed disabled:opacity-40">
    {pending ? <Loader2 className="size-6 animate-spin motion-reduce:animate-none" aria-hidden /> : <Play className="size-6 fill-current" aria-hidden />}
  </button>;
}

export const albumGrid = "-mx-2 grid grid-cols-2 gap-x-2 gap-y-4 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5 2xl:grid-cols-6";

export function Section({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  const id = `section-${title.toLowerCase().replace(/[^a-z]+/g, "-")}`;
  return <section aria-labelledby={id} className="mt-10">
    <div className="mb-3 flex items-center justify-between gap-3">
      <h2 id={id} className="text-2xl font-bold">{title}</h2>
      {action}
    </div>
    {children}
  </section>;
}

export function songFromArtistItem(item: YtArtistItem): SongRowSong {
  // Trust the server's verdict (songs here often lack durations); only older servers need the local check.
  const allowed = item.importable ?? (!!item.video_id && importable({ id: item.video_id,
    music_video_type: item.music_video_type, duration_seconds: item.duration_seconds, artist_ids: item.artist_ids }));
  return { videoId: item.video_id, title: item.title, importable: allowed && !!item.video_id, library: item.library,
    artist: item.artist, album: item.album, thumbnail_url: item.thumbnail_url, duration_seconds: item.duration_seconds,
    artistIds: item.artist_ids, explicit: item.explicit, origin: item.origin, also: item.also };
}

/** Plays from the first ready song, else the first song that can be added. */
export function playIndex(songs: SongRowSong[], status: (song: SongRowSong) => string) {
  const ready = songs.findIndex((song) => status(song) === "ready");
  return ready >= 0 ? ready : songs.findIndex((song) => status(song) !== "unavailable");
}

/** Shuffle, library and "…" controls beside the album's Play button. */
function AlbumToolbar({ album, songs, artistId, context }: { album: YtAlbum; songs: SongRowSong[]; artistId?: string; context: { albumId: string } }) {
  const player = usePlayer();
  const store = useImportStore();
  const snapshot = useImports();
  const actions = useBrowserActions();
  const { showToast } = useToast();
  const saved = albumStore.has(album.browse_id);
  const toggleSaved = () => void albumStore.toggle({ id: album.browse_id, title: album.title, artist: album.artist ?? "Various artists", artworkUrl: album.thumbnail_url })
    .then((now) => showToast(now ? `Saved ${album.title} to Your Library` : `Removed ${album.title} from Your Library`, now ? "success" : "neutral"))
    .catch((failure: unknown) => showToast(failure instanceof Error ? failure.message : "That didn’t work.", "error"));
  useEffect(() => { void albumStore.load(); }, []);
  const playable = songs.filter((song) => song.videoId && songStatus(song, snapshot.entries[song.videoId]) !== "unavailable");
  const shuffle = () => {
    const order = shuffled(songs);
    const first = order.findIndex((song) => song.videoId && songStatus(song, snapshot.entries[song.videoId]) !== "unavailable");
    if (first >= 0) store?.play(order, first, context);
  };
  const items = (): ActionMenuItem[] => {
    const ready = songs.flatMap((song) => song.videoId ? [snapshot.entries[song.videoId]?.playable].filter((item) => !!item) : []);
    return [
      { label: "Play next", disabled: !ready.length || !player?.ready, onSelect: () => {
        void player?.enqueue(ready, true).then((added) => { if (added) showToast("Playing next", "success"); });
      } },
      { label: "Add to queue", disabled: !ready.length || !player?.ready, onSelect: () => {
        void player?.enqueue(ready).then((added) => { if (added) showToast("Added to the queue", "success"); });
      } },
      { label: "Add to playlist…", disabled: !store || !playable.length,
        onSelect: () => openPlaylistPicker({ title: album.title, nameNewAfterTitle: true, trackIds: () => store!.albumTracks(album.browse_id, songs) }) },
      ...(playable.some((song) => !snapshot.linked.has(song.videoId!)) ? [{ label: "Add all songs to library", disabled: !store, onSelect: () => void store?.addAlbum(album.browse_id, songs) }] : []),
      ...(actions && canRadio(artistId) ? [{ label: "Start album radio", disabled: !player?.ready,
        onSelect: () => actions.startRadio({ kind: "album", title: album.title, artistId, artistName: album.artist, albumId: album.browse_id }) }] : []),
      shareItem(album.title, albumPageHref(album.browse_id), showToast),
      // Only when some of its songs are in Mint.
      ...(versions && songs.some((song) => song.videoId && snapshot.linked.has(song.videoId)) ? [{ label: "Versions", onSelect: () => openVersions({ title: album.title, album: albumRef(album.browse_id) }) }] : []),
      ...featureAlbumItems(album.browse_id, album.title),
    ];
  };
  const versions = useVersionsOffered();
  const more = useActionMenu(album.title, items);
  return <>
    <button type="button" aria-label={`Shuffle ${album.title}`} title="Shuffle" disabled={!store || !playable.length || !player?.ready} onClick={shuffle}
      className="grid size-11 place-items-center rounded-full text-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40">
      <Shuffle className="size-6" aria-hidden />
    </button>
    <button type="button" aria-label={saved ? `Remove ${album.title} from Your Library` : `Save ${album.title} to Your Library`} aria-pressed={saved}
      title={saved ? "Remove from Your Library" : "Save to Your Library"} onClick={toggleSaved}
      className={`grid size-11 place-items-center rounded-full hover:text-fg focus-visible:outline-2 focus-visible:outline-mint ${saved ? "text-mint" : "text-muted"}`}>
      <Heart className="size-6" fill={saved ? "currentColor" : "none"} aria-hidden />
    </button>
    <AlbumProgress songs={songs} />
    {more.trigger({ className: "sm:opacity-100" })}
    {more.menu}
  </>;
}

/** How far the songs being added have come. */
function AlbumProgress({ songs }: { songs: SongRowSong[] }) {
  const snapshot = useImports();
  const statuses = songs.map((song) => songStatus(song, song.videoId ? snapshot.entries[song.videoId] : null));
  if (!statuses.includes("importing")) return null;
  const eligible = statuses.filter((status) => status !== "unavailable").length;
  const done = statuses.filter((status) => status === "ready" || status === "preparing").length;
  return <span role="status" className="inline-flex min-h-11 items-center gap-2 px-2 text-sm font-semibold text-muted">
    <ProgressRing progress={done / eligible} /> Adding {done} of {eligible}…
  </span>;
}

/** An album's tracks as song rows (shared by the album page and Home's album Play), or other tracks of its page. */
export function ytAlbumSongs(album: YtAlbum, tracks = album.tracks): SongRowSong[] {
  return tracks.map((track) => ({
    videoId: track.video_id, title: track.title, importable: track.importable && !!track.video_id, library: track.library,
    artist: track.artist ?? album.artist, thumbnail_url: track.thumbnail_url ?? album.thumbnail_url, duration_seconds: track.duration_seconds,
    artistIds: track.artist ? track.artist_ids : album.artist_ids, explicit: track.explicit, origin: track.origin, also: track.also,
  }));
}

async function loadSong(id: string, signal: AbortSignal) {
  const song = (await cobaltPlayerItems([id], signal)).get(id);
  if (!song?.albumId) throw new Error("This song isn’t available here.");
  return songAlbumPath({ ...song, albumId: song.albumId });
}

/** A shared song link: opens the song's album with that song pointed out. */
export function BrowserSongPage({ id }: { id: string }) {
  const [retry, setRetry] = useState(0);
  const loaded = useLoaded<string>(id, loadSong, retry);
  const href = loaded?.value;
  useEffect(() => { if (href) navigate(href, true, { scroll: false }); }, [href]);
  return loaded?.error ? <><BackButton /><LoadError message={loaded.error} onRetry={() => setRetry((value) => value + 1)} /></> : <Skeleton label="Opening the song…" />;
}

export function BrowserAlbumPage({ id }: { id: string }) {
  const [retry, setRetry] = useState(0);
  const loaded = useLoaded<YtAlbum>(id, loadAlbum, retry);
  const store = useImportStore();
  const album = loaded?.value;
  const songs = useMemo(() => album ? ytAlbumSongs(album) : [], [album]);
  const folder = useMemo(() => album ? ytAlbumSongs(album, album.folder) : [], [album]);
  useEffect(() => { if (songs.length || folder.length) store?.seed([...songs, ...folder]); }, [store, songs, folder]);
  if (!loaded) return <><BackButton /><Skeleton label="Loading album…" /></>;
  if (!album) return <><BackButton /><LoadError message={loaded.error ?? "This album could not load."} onRetry={() => setRetry((value) => value + 1)} /></>;
  const seconds = songs.every((song) => song.duration_seconds) && songs.length
    ? songs.reduce((sum, song) => sum + (song.duration_seconds ?? 0), 0) : null;
  const artistId = album.artist_ids[0], playlist = pluginPlaylist(album.browse_id, album.album_type);
  const context = { albumId: album.browse_id };
  const metadata = <PlaylistByline songs={songs.length} duration={seconds ? totalDuration(seconds) : null}
    name={playlist ? album.artist ?? album.origin?.from : album.artist && artistId ? <Link href={artistPageHref(artistId)} className="hover:underline">{album.artist}</Link> : album.artist || "Various artists"}
    extra={<>{album.year && <><span aria-hidden>·</span><span>{album.year}</span></>}{album.also.length > 0 && <AlsoMark also={album.also} className="mr-0" />}</>} />;
  return <section className="mx-auto max-w-6xl">
    <BackButton />
    <CollectionHeader title={album.title} artworkUrl={album.thumbnail_url} eyebrow={<p className="text-sm font-semibold text-muted">{playlist ? "Playlist" : album.album_type ?? "Album"}</p>} metadata={metadata} description={album.description} />
    <div className="mb-6 flex flex-wrap items-center gap-3">
      <CollectionPlayButton label={album.title} songs={songs} onPlay={() => store?.playAlbum(album.browse_id, songs)} />
      <AlbumToolbar album={album} songs={songs} artistId={artistId} context={context} />
    </div>
    {songs.length ? <SongTrackList album={!playlist} label={`Songs in ${album.title}`} rows={songs.map((song) => ({ song, context }))} context={context} />
      : <p className="py-8 text-muted">{playlist ? "This playlist" : "This album"} has no songs to show.</p>}
    {folder.length > 0 && <section aria-labelledby="also-in-folder" className="mt-8">
      <h2 id="also-in-folder" className="mb-1 text-sm font-semibold text-muted">Also in this folder</h2>
      <SongTrackList album label="Also in this folder" search={false} rows={folder.map((song) => ({ song, context }))} context={context} />
    </section>}
    {album.origin && <OriginLine origin={album.origin} />}
  </section>;
}

/** Library album pages: a way to add the songs from this album that aren't in the library yet. */
export function LibraryAlbumCompletion({ artist, album }: { artist: string; album: string }) {
  const key = JSON.stringify([artist, album]);
  const link = useLoaded<string | null>(key, loadAlbumLinkByKey, 0);
  const browseId = link?.value ?? null;
  if (!browseId) return null;
  return <div className="mt-8">
    <Link href={albumPageHref(browseId)} className="inline-flex min-h-11 items-center gap-2 rounded-full px-4 text-sm font-semibold text-muted ring-1 ring-line hover:text-fg hover:ring-fg">
      <Plus className="size-4" aria-hidden />Complete this album
    </Link>
  </div>;
}

function loadAlbumLinkByKey(key: string, signal: AbortSignal) {
  const [artist, album] = JSON.parse(key) as [string, string];
  return loadLibraryAlbumLink(artist, album, signal);
}
