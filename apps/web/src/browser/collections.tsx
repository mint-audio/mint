import { playlistMenu } from "@mint/client/playlist-menu";
import React, { useCallback, useEffect, useState } from "react";
import type { TrackView } from "@mint/core/events";
import { Heart } from "lucide-react";
import { useActionMenu } from "@/components/app/action-menu";
import { openPlaylistPicker } from "@/components/app/playlist-picker";
import type { SongSort } from "@mint/client/playback";
import { CollectionActions } from "@/components/app/collection-actions";
import { usePageWash } from "@/components/app/page-wash";
import { LIKED_COLORS } from "@mint/client/home";
import { CollectionHeader, isImporting, MusicTrackList, PlaylistByline } from "@/components/app/music-track-list";
import { lastMusic, musicRequest, onlyLike } from "@/lib/music-client";
import Link from "./link";
import { PagesFooter, useInfinitePages, useLoadAllWhile } from "./infinite-pages";
import { LibraryHome } from "./library-home";
import { DraftPlaylist, PlaylistDetailView } from "./playlist-detail";
import { errorMessage as message, lastPlaylistPage, loadPlaylistPage, pillButton as button, savedSort, SongSortSelect, useOpenings, type PlaylistPage } from "./playlist-actions";


/** `?tab=likes` keeps opening Liked Songs; every other `/app/collection` URL is the playlists page. */
export function BrowserCollections({ tab }: { tab: "playlists" | "likes" }) {
  return <section className="mx-auto max-w-6xl">{tab === "likes" ? <Likes /> : <LibraryHome />}</section>;
}

export function BrowserCollectionDetail({ id }: { id: string }) {
  return id === "new" ? <DraftPlaylist /> : <SavedCollectionDetail id={id} />;
}

type PlaylistShown = { id: string; data: PlaylistPage; sort: SongSort | ""; /** Goes up when the newest is another than was shown from last time. */ round?: number } | { id: string; error: string } | null;
function lastShown(id: string): PlaylistShown {
  const sort = savedSort(id), data = lastPlaylistPage(id, sort);
  return data ? { id, data, sort } : null;
}

function SavedCollectionDetail({ id }: { id: string }) {
  const [result, setResult] = useState<PlaylistShown>(() => lastShown(id));
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    let active = true;
    const sort = savedSort(id), last = lastShown(id);
    void loadPlaylistPage(id, 0, sort)
      .then((data) => { if (active) setResult((shown) => {
        if (shown?.id !== id || !("data" in shown)) return { id, data, sort };
        // Sorted another way meanwhile, or nothing new.
        return shown.sort !== sort || JSON.stringify(shown.data) === JSON.stringify(data) ? shown : { id, data, sort, round: (shown.round ?? 0) + 1 };
      }); })
      .catch((failure: unknown) => { if (active) setResult((shown) => shown?.id === id && "data" in shown ? shown : { id, error: message(failure) }); });
    if (last) queueMicrotask(() => { if (active) setResult((shown) => shown?.id === id ? shown : last); });
    // The page shown from last time loads itself again after a change, and this answer may be from before it.
    const changed = (event: Event) => { if (last && !("data" in last && last.data.rules === null && onlyLike(event))) active = false; };
    window.addEventListener("mint:music-changed", changed);
    return () => { active = false; window.removeEventListener("mint:music-changed", changed); };
  }, [id, retry]);
  const current = result?.id === id ? result : null;
  if (current && "data" in current) return <PlaylistDetailView key={`${id}:${current.sort}:${current.round ?? 0}`} initial={current.data} sort={current.sort}
    onSort={async (sort) => { const data = await loadPlaylistPage(id, 0, sort); setResult((shown) => shown?.id === id ? { id, data, sort } : shown); }} />;
  if (current && "error" in current) return <section><h1 className="text-3xl font-bold">Playlist</h1>
    <p role="alert" className="my-4 text-warn">{current.error}</p>
    <button type="button" className={button} onClick={() => { setResult(null); setRetry((value) => value + 1); }}>Try again</button>
    <Link href="/app/collection" className="ml-4 inline-flex min-h-11 items-center text-mint underline">Playlists</Link>
  </section>;
  return <p role="status" className="text-muted">Loading playlist…</p>;
}

type LikesPage = { tracks: TrackView[]; nextPage: number | null; total: number; importing?: number };
type LikesChunk = { tracks: TrackView[]; hasMore: boolean; total: number; importing: number };
const likesPath = (page: number, sort: SongSort | "") => `likes?page=${page}${sort && `&sort=${sort}`}`;
const likesChunk = (result: LikesPage): LikesChunk => ({ tracks: result.tracks, hasMore: result.nextPage !== null, total: result.total, importing: result.importing ?? 0 });
const fetchLikes = (page: number, sort: SongSort | "" = "") => musicRequest<LikesPage>(likesPath(page, sort)).then(likesChunk);

async function allLikes(sort: SongSort | "") {
  const ids: string[] = [];
  for (let page = 0; ; page++) {
    const { tracks, hasMore } = await fetchLikes(page, sort);
    ids.push(...tracks.map((track) => track.id));
    if (!hasMore) return ids;
  }
}

function Likes() {
  const [view, setView] = useState<{ sort: SongSort | ""; pages: LikesChunk[]; round?: number }>(() => {
    const sort = savedSort("likes"), last = lastMusic<LikesPage>(likesPath(0, sort));
    return { sort, pages: last ? [likesChunk(last)] : [] };
  });
  const [shown] = useState(view);
  useEffect(() => {
    // Without pages from last time, the list below loads its own.
    if (!shown.pages.length) return;
    let active = true;
    fetchLikes(0, shown.sort).then((first) => {
      if (active) setView((now) => now !== shown || JSON.stringify(first) === JSON.stringify(shown.pages[0]) ? now : { sort: shown.sort, pages: [first], round: 1 });
    }, () => { /* What is shown stays. */ });
    // The list below loads itself again after a change, and this answer may be from before it.
    const changed = () => { active = false; };
    window.addEventListener("mint:music-changed", changed);
    return () => { active = false; window.removeEventListener("mint:music-changed", changed); };
  }, [shown]);
  return <LikedSongs key={`${view.sort}:${view.round ?? 0}`} initial={view.pages} sort={view.sort}
    onSort={async (sort) => { const first = await fetchLikes(0, sort); setView({ sort, pages: [first] }); }} />;
}

function LikedSongs({ initial, sort, onSort }: { initial: LikesChunk[]; sort: SongSort | ""; onSort: (sort: SongSort | "") => Promise<void> }) {
  const pager = useInfinitePages(useCallback((page: number) => fetchLikes(page, sort), [sort]), initial);
  const collection = { kind: "native-liked" as const, id: "", sort: sort || undefined };
  const more = useActionMenu("Liked Songs", playlistMenu({ liked: true }, { addTo: true }, useOpenings()("Liked Songs"))
    .map(({ label, opening }) => opening ?? { label, onSelect: () => openPlaylistPicker({ title: "Liked Songs", trackIds: () => allLikes(sort) }) }));
  const [searching, setSearching] = useState(false);
  useLoadAllWhile(searching, pager);
  usePageWash(LIKED_COLORS[0], LIKED_COLORS[1], LIKED_COLORS[0]);
  const { pages, error } = pager;
  const tracks = pages.length ? pages.flatMap((page) => page.tracks) : null;
  const total = pages[0]?.total ?? 0;
  const unloadedImporting = Math.max(0, (pages[0]?.importing ?? 0) - (tracks?.filter(isImporting).length ?? 0));
  return <>
    <CollectionHeader title="Liked Songs"
      artwork={<div className="liked-sleeve grid size-full place-items-center" aria-hidden><Heart className="size-16 fill-current sm:size-24" /></div>}
      eyebrow={<p className="text-sm font-semibold text-muted"><Link href="/app/collection" className="hover:underline">Playlist</Link></p>}
      metadata={tracks && <PlaylistByline name="Your favorites" songs={total} />} />
    {tracks && !tracks.length && <div className="mb-6"><CollectionActions hero collection={{ kind: "native-liked", id: "" }} empty={!total} label="Liked Songs" /></div>}
    {tracks?.length ? <MusicTrackList toolbar={<>
      <CollectionActions hero collection={collection} empty={!total} label="Liked Songs" />
      {more.trigger({ className: "sm:opacity-100" })}{more.menu}
      <SongSortSelect list="likes" value={sort} choose={onSort} />
    </>} playAsQueue entries={tracks.map((track) => ({ key: track.id, track }))} hearts label="Liked Songs" importFilter="mint:likes:importing" searchLabel="Search in Liked Songs" onSearching={setSearching} loadingMore={pager.more} unloadedImporting={unloadedImporting} /> : null}
    {tracks && !tracks.length && !pager.more ? <p className="py-8 text-muted">Songs you like will appear here. Tap the heart on any song.</p> : null}
    {!tracks && !error && <p role="status" className="py-8 text-muted">Loading Liked Songs…</p>}
    <PagesFooter more={pager.more} loading={pager.loading} error={pager.error} retry={pager.retry} sentinel={pager.sentinel} />
  </>;
}
