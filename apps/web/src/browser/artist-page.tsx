import { useEffect, useMemo, useState } from "react";
import clsx from "clsx";
import { Check, Play, Search, Shuffle, X } from "lucide-react";
import { useActionMenu, type ActionMenuItem } from "@/components/app/action-menu";
import { useToast } from "@/components/ui/toast";
import { useBrowserActions } from "@/lib/browser-actions";
import { followStore } from "./artist-follows";
import { followItems, useCatalogArtistMenu } from "./catalog-artist-menu";
import { Artwork } from "@/components/artwork";
import { AlsoMark, ExplicitMark } from "@/components/ui/primitives";
import { MusicItem } from "@/components/app/music-item";
import { Tile } from "@/components/app/shelf";
import { PageArt } from "@/components/app/page-wash";
import { TrackMenuButton, usePlayer } from "@/components/app/player";
import { LikeButton } from "@/components/app/like-button";
import { likeableTrack } from "@/components/app/likes-store";
import { fetchCatalog, shuffled } from "@/lib/browser-catalog";
import { spreadShuffled } from "@mint/client/queue";
import { getShuffleMode } from "@/lib/shuffle-mode";
import { shareItem } from "@/lib/share-link";
import { filterReleases, hasBothKinds, mayHaveMore, releaseFilters, releaseLabel, type ReleaseFilter } from "@mint/client/releases";
import { formatDuration } from "@/lib/format";
import { artistPlayerId, collectionIdentity, type PlayerCollection, type PlayerItem } from "@/lib/player-protocol";
import {
  BackButton, CollectionPlayButton, LoadError, Section, Skeleton, albumGrid, albumPageHref, artistPageHref, playIndex,
  songFromArtistItem, useLoaded,
} from "./catalog-pages";
import {
  loadLibraryArtistLink, loadArtist, loadArtistReleases, loadArtistSongs, albumIdPattern, artistIdPattern, type YtArtist, type YtArtistItem, type YtArtistReleases,
  type YtArtistSongs,
} from "./catalog-api";
import { useImportStore } from "./imports";
import { canFollow, canRadio } from "@mint/client/plugins";
import { OriginLine } from "@/components/app/song-origin";
import Link from "./link";
import { ArtistParts } from "./features/artist";
import { artistPlaysPath, artistPlaysText } from "@mint/client/wrapped";
import { musicRequest } from "@/lib/music-client";
import { SongRow, type SongRowSong } from "./song-row";

/** "All songs" grows in chunks this size. */
export const SONG_PAGE = 50;
const POPULAR = 5, POPULAR_EXPANDED = 10;

/** The listener's own copy of an artist: songs and albums from the library catalog. */
export type LibraryArtist = { id: string; name: string; thumb: string | null; songs: PlayerItem[]; songTotal: number; albums: PlayerItem[] };

/** Library songs and albums for one `ar_` artist; an artist with nothing in the library loads as empty. */
export async function loadLibraryArtist(id: string, signal: AbortSignal, fetcher: typeof fetch = fetch): Promise<LibraryArtist> {
  const identity = collectionIdentity(id);
  if (!identity || !id.startsWith("ar_")) throw new Error("This artist link isn’t valid.");
  const query = (type: string, size: number) => new URLSearchParams({ kind: "artist", id, type, sort: "album", size: String(size), start: "0" });
  const [artist, songs, albums] = await Promise.all([
    fetchCatalog(query("artist", 1), signal, fetcher), fetchCatalog(query("track", 500), signal, fetcher), fetchCatalog(query("album", 100), signal, fetcher),
  ]);
  const head = artist.items[0];
  return { id, name: head?.title || identity.artist, thumb: head?.thumb ?? songs.items[0]?.thumb ?? null,
    songs: songs.items.filter((item) => item.type === "track"), songTotal: songs.total, albums: albums.items.filter((item) => item.type === "album") };
}

const normalized = (value: string | null | undefined) => (value ?? "").normalize("NFKC").toLocaleLowerCase().replace(/\s+/g, " ").trim();

/** Case-insensitive match on title, album or artist; every word must match. */
export function matchesQuery(query: string, ...fields: (string | null | undefined)[]) {
  const words = normalized(query).split(" ").filter(Boolean);
  if (!words.length) return true;
  const haystack = fields.map(normalized).join(" ");
  return words.every((word) => haystack.includes(word));
}

const chip = "inline-flex min-h-11 items-center gap-2 rounded-full px-4 text-sm font-semibold";
const filterChip = (active: boolean) => clsx("min-h-11 rounded-full px-4 text-sm font-semibold transition-colors focus-visible:outline-2 focus-visible:outline-mint",
  active ? "bg-fg text-bg" : "bg-elevated text-fg hover:bg-hover");
const libraryAlbumHref = (id: string) => `/app/library/albums/${encodeURIComponent(id)}?type=track`;

function SongFilter({ label, value, onChange }: { label: string; value: string; onChange: (value: string) => void }) {
  return <label className="relative flex min-h-11 w-full items-center sm:w-64">
    <span className="sr-only">{label}</span>
    <Search className="pointer-events-none absolute left-3 size-4 text-muted" aria-hidden />
    <input type="search" value={value} onChange={(event) => onChange(event.target.value)} placeholder={label} maxLength={100}
      className="min-h-11 w-full rounded-full bg-elevated pl-9 pr-10 text-sm placeholder:text-muted focus-visible:outline-2 focus-visible:outline-mint" />
    {value && <button type="button" aria-label="Clear search" onClick={() => onChange("")}
      className="absolute right-1 grid size-9 place-items-center rounded-full text-muted hover:text-fg"><X className="size-4" aria-hidden /></button>}
  </label>;
}

function ShowMore({ shown, total, onMore, noun }: { shown: number; total: number; onMore: () => void; noun: string }) {
  return <div className="mt-2 flex flex-wrap items-center gap-3 px-2">
    {shown < total && <button type="button" onClick={onMore} className={`${chip} bg-elevated hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint`}>
      Show more</button>}
    <p role="status" className="text-sm text-muted tabular">Showing {Math.min(shown, total).toLocaleString()} of {total.toLocaleString()} {noun}</p>
  </div>;
}

function RowSkeleton({ label, rows = 5 }: { label: string; rows?: number }) {
  return <div aria-busy="true">
    <p role="status" className="sr-only">{label}</p>
    <div className="space-y-2" aria-hidden="true">{Array.from({ length: rows }, (_, index) => <div key={index} className="flex items-center gap-3 px-2 py-1.5">
      <div className="size-12 animate-pulse rounded bg-elevated motion-reduce:animate-none" />
      <div className="flex-1 space-y-2"><div className="h-4 w-1/3 rounded bg-elevated" /><div className="h-3 w-1/5 rounded bg-elevated" /></div>
    </div>)}</div>
  </div>;
}

/** A library song, laid out like SongRow; it plays from the artist's library collection. */
function LibrarySongRow({ item, collection }: { item: PlayerItem; collection: PlayerCollection }) {
  const player = usePlayer();
  const current = player?.state.track?.id === item.id;
  const disabled = !player?.ready || player.busy;
  const play = () => { if (!disabled) player?.command({ action: "collection", collection, id: item.id, occurrenceId: item.occurrenceId, shuffle: false }); };
  const subtitle = [item.artist, item.album].filter(Boolean).join(" · ");
  return <MusicItem as="li" item={item} onClick={(event) => { if (!(event.target as Element).closest("button,a")) play(); }}
    className="group flex min-h-14 cursor-pointer items-center gap-3 rounded-control px-2 py-1.5 hover:bg-hover focus-within:bg-hover">
    <button type="button" onClick={play} disabled={disabled} aria-label={`Play ${item.title}`}
      className="relative grid size-12 shrink-0 place-items-center overflow-hidden rounded focus-visible:outline-2 focus-visible:outline-mint disabled:cursor-not-allowed">
      <Artwork track={{ artworkUrl: item.thumb ?? "" }} className="size-12 rounded" />
      <span className="absolute inset-0 grid place-items-center bg-bg/50 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100">
        <Play className="size-4 fill-current text-fg" aria-hidden /></span>
    </button>
    <div className="min-w-0 flex-1">
      <p className={clsx("truncate font-semibold", current && "text-mint")}>{item.title}</p>
      {(subtitle || item.explicit) && <p className="truncate text-sm text-muted">{item.explicit && <ExplicitMark />}{subtitle}</p>}
    </div>
    {item.duration ? <span className="hidden text-sm tabular-nums text-muted sm:inline">{formatDuration(item.duration / 1000)}</span> : null}
    {likeableTrack(item.id) ? <LikeButton target={{ trackId: item.id }} title={item.title} size="sm" className="song-row-like" /> : <span className="size-9 shrink-0" aria-hidden="true" />}
    <TrackMenuButton item={item} />
  </MusicItem>;
}

function LibrarySongs({ library, filterable }: { library: LibraryArtist; filterable: boolean }) {
  const [query, setQuery] = useState("");
  const [shown, setShown] = useState(filterable ? SONG_PAGE : POPULAR);
  const collection: PlayerCollection = { kind: "artist", id: library.id };
  const matches = library.songs.filter((item) => matchesQuery(query, item.title, item.album));
  return <>
    {filterable && library.songs.length > POPULAR && <div className="mb-3"><SongFilter label="Search in artist" value={query} onChange={(value) => { setQuery(value); setShown(SONG_PAGE); }} /></div>}
    {matches.length ? <ol>{matches.slice(0, shown).map((item) => <LibrarySongRow key={item.occurrenceId ?? item.id} item={item} collection={collection} />)}</ol>
      : <p className="px-2 py-4 text-muted">No songs match “{query}”.</p>}
    {matches.length > (filterable ? SONG_PAGE : POPULAR) && <ShowMore shown={shown} total={matches.length} noun="songs"
      onMore={() => setShown((value) => value + SONG_PAGE)} />}
    {library.songTotal > library.songs.length && <p className="mt-2 px-2 text-sm text-muted">
      <Link href={`/app/library?q=${encodeURIComponent(library.name)}`} className="hover:underline">See all {library.songTotal.toLocaleString()} songs in your library</Link></p>}
  </>;
}

/** Every catalog song, most popular first, revealed in chunks with an in-artist filter. */
export function AllSongs({ songs, context, initialShown = SONG_PAGE }: { songs: SongRowSong[]; context: { artistId: string }; initialShown?: number }) {
  const [query, setQuery] = useState("");
  const [shown, setShown] = useState(initialShown);
  const matches = useMemo(() => songs.filter((song) => matchesQuery(query, song.title, song.album)), [songs, query]);
  return <>
    <div className="mb-3"><SongFilter label="Search in artist" value={query} onChange={(value) => { setQuery(value); setShown(SONG_PAGE); }} /></div>
    {matches.length ? <ol>{matches.slice(0, shown).map((song, index) => <SongRow key={`${song.videoId ?? "row"}:${index}`} songs={matches} index={index}
      context={context} showAlbum />)}</ol> : <p className="px-2 py-4 text-muted">No songs match “{query}”.</p>}
    {matches.length > 0 && <ShowMore shown={shown} total={matches.length} noun="songs" onMore={() => setShown((value) => value + SONG_PAGE)} />}
  </>;
}

/** The full list of releases grows in chunks this size. */
const RELEASE_PAGE = 60;
const loadReleases = (id: string, signal: AbortSignal) => loadArtistReleases(id, signal);

const tileClass = "min-w-0 rounded-lg p-2 transition-colors hover:bg-hover focus-within:bg-hover";

function AlbumsAndSingles({ artistId, albums: latest, libraryAlbums }: { artistId: string; albums: YtArtistItem[]; libraryAlbums: PlayerItem[] }) {
  const [filter, setFilter] = useState<ReleaseFilter>("all");
  const [all, setAll] = useState(false);
  const [retry, setRetry] = useState(0);
  const [shown, setShown] = useState(RELEASE_PAGE);
  const full = useLoaded<YtArtistReleases>(all ? artistId : null, loadReleases, retry);
  const albums = (all && full?.value?.items) || latest;
  const owned = useMemo(() => new Map(libraryAlbums.map((album) => [normalized(album.title), album])), [libraryAlbums]);
  const visible = filterReleases(albums, filter);
  return <Section title="Albums & singles" action={hasBothKinds(albums) ? <div role="group" aria-label="Filter releases" className="flex flex-wrap gap-2">
    {releaseFilters.map(([value, label]) =>
      <button key={value} type="button" aria-pressed={filter === value} onClick={() => { setFilter(value); setShown(RELEASE_PAGE); }} className={filterChip(filter === value)}>{label}</button>)}
  </div> : undefined}>
    <ul className={albumGrid}>{visible.slice(0, shown).map((item, index) => {
      const inLibrary = owned.get(normalized(item.title));
      const subtitle = releaseLabel(item);
      const body = <>
        <span className="relative block">
          <Artwork track={{ artworkUrl: item.thumbnail_url ?? "" }} className="aspect-square w-full rounded-lg shadow-floating" />
          {inLibrary && <span className="absolute right-2 bottom-2 grid size-6 place-items-center rounded-full bg-mint text-mint-ink shadow-floating" title="In your library">
            <Check className="size-3.5" strokeWidth={3} aria-hidden /></span>}
        </span>
        <span className="mt-2 block truncate text-sm font-semibold">{item.title}</span>
        <span className="mt-0.5 block truncate text-xs text-muted"><AlsoMark also={item.also} />{subtitle}{inLibrary && <span className="sr-only">, in your library</span>}</span>
      </>;
      const href = albumIdPattern.test(item.provider_id) ? albumPageHref(item.provider_id) : inLibrary ? libraryAlbumHref(inLibrary.id) : null;
      if (!href) return <li key={`${item.provider_id}:${index}`} className={tileClass}>{body}</li>;
      return <Tile key={`${item.provider_id}:${index}`} href={href} title={item.title} item={inLibrary} className={tileClass}>
        <Link href={href} className="block focus-visible:outline-2 focus-visible:outline-mint">{body}</Link>
      </Tile>;
    })}</ul>
    {all && full?.value ? (visible.length > RELEASE_PAGE || !full.value.complete) && <ShowMore shown={shown} total={visible.length} noun={full.value.complete ? "releases" : "newest releases"}
      onMore={() => setShown((value) => value + RELEASE_PAGE)} />
      : all && full?.error ? <div role="alert" className="mt-2 flex flex-wrap items-center gap-3 px-2 text-sm text-warn">
        <span>The rest couldn’t load.</span>
        <button type="button" onClick={() => setRetry((value) => value + 1)} className={`${chip} bg-elevated text-fg hover:bg-hover`}>Try again</button>
      </div>
      : mayHaveMore(latest) && <button type="button" disabled={all} aria-busy={all} onClick={() => setAll(true)}
        className={`${chip} mt-2 bg-elevated hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint`}>{all ? "Loading…" : "See all"}</button>}
  </Section>;
}

function LibraryAlbums({ albums }: { albums: PlayerItem[] }) {
  return <Section title="Albums">
    <ul className={albumGrid}>{albums.map((item) => <Tile key={item.id} href={libraryAlbumHref(item.id)} title={item.title} item={item} className={tileClass}>
      <Link href={libraryAlbumHref(item.id)} className="block focus-visible:outline-2 focus-visible:outline-mint">
        <Artwork track={{ artworkUrl: item.thumb ?? "" }} className="aspect-square w-full rounded-lg shadow-floating" />
        <span className="mt-2 block truncate text-sm font-semibold">{item.title}</span>
        <span className="mt-0.5 block truncate text-xs text-muted">Album</span>
      </Link>
    </Tile>)}</ul>
  </Section>;
}

function RelatedArtists({ related }: { related: YtArtistItem[] }) {
  const menu = useCatalogArtistMenu();
  return <Section title="Fans also like">
    <ul className={albumGrid}>{related.map((item, index) => {
      const body = <>
        <Artwork track={{ artworkUrl: item.thumbnail_url ?? "" }} className="aspect-square w-full rounded-full! shadow-floating" />
        <span className="mt-2 block truncate text-sm font-semibold">{item.title}</span>
        <span className="mt-0.5 block text-xs text-muted">Artist</span>
      </>;
      if (!artistIdPattern.test(item.provider_id)) return <li key={`${item.provider_id}:${index}`} className={tileClass}>{body}</li>;
      return <Tile key={`${item.provider_id}:${index}`} href={artistPageHref(item.provider_id)} title={item.title} className={tileClass}
        menu={menu({ id: item.provider_id, name: item.title, thumbnailUrl: item.thumbnail_url })}>
        <Link href={artistPageHref(item.provider_id)} className="block focus-visible:outline-2 focus-visible:outline-mint">{body}</Link>
      </Tile>;
    })}</ul>
  </Section>;
}

type ArtistPlays = { plays: number; items: { item: PlayerItem }[] };
const loadPlays = (name: string) => musicRequest<ArtistPlays>(artistPlaysPath(name).replace("/api/music/", ""));
const heroPill = "inline-flex min-h-8 items-center gap-2 rounded-full bg-bg/40 px-3 text-xs font-semibold text-fg ring-1 ring-fg/20 hover:ring-fg";

/** How often the listener played this artist; a tap plays the songs they played most. Nothing until it is known. */
function YourPlays({ name }: { name: string }) {
  const player = usePlayer();
  const plays = useLoaded<ArtistPlays>(name, loadPlays, 0)?.value;
  const text = artistPlaysText(plays);
  if (!plays || !text) return null;
  return <button type="button" title="Play your top songs" aria-label={`${text}. Play your top songs by ${name}`} disabled={!player?.ready || player.busy}
    onClick={() => void player?.command({ action: "items", items: plays.items.map(({ item }) => item) })} className={`${heroPill} focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-60`}>
    <Play className="size-3 fill-current" aria-hidden />{text}</button>;
}

function Hero({ name, playedAs, thumbnail, librarySongs, anchor }: { name: string; /** The artist's name in the library, when it may differ. */ playedAs?: string; thumbnail: string | null; librarySongs: number; anchor: string }) {
  return <header className="artist-hero mb-6">
    <div className="artist-hero-portrait" aria-hidden="true">
      <Artwork track={{ artworkUrl: thumbnail ?? "" }} eager className="h-full w-full rounded-full" />
    </div>
    <div className="min-w-0">
      <p className="text-sm font-semibold text-fg/80">Artist</p>
      <h1 className="break-words text-4xl font-extrabold tracking-tight sm:text-6xl">{name}</h1>
      <div className="mt-4 flex flex-wrap gap-2 empty:hidden">
      {librarySongs > 0 && <a href={`#${anchor}`} className={heroPill}>
        <span className="grid size-4 place-items-center rounded-full bg-mint text-mint-ink"><Check className="size-3" strokeWidth={3} aria-hidden /></span>
        In your library · {librarySongs.toLocaleString()} {librarySongs === 1 ? "song" : "songs"}</a>}
      <YourPlays name={playedAs ?? name} />
      </div>
    </div>
  </header>;
}

const shuffleButton = "grid size-11 place-items-center rounded-full text-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:cursor-not-allowed disabled:opacity-40";

/** Play/Shuffle for catalog songs: missing songs are added first, then played. */
function CatalogActions({ name, songs, context, thumbnail }: { name: string; songs: SongRowSong[]; context: { artistId: string }; thumbnail?: string | null }) {
  const store = useImportStore();
  const player = usePlayer();
  const actions = useBrowserActions();
  const { showToast } = useToast();
  const following = followStore.has(context.artistId);
  const followActions = () => followItems({ id: context.artistId, name, thumbnailUrl: thumbnail }, showToast);
  const radio = () => actions?.startRadio({ kind: "artist", title: name, artistId: context.artistId, artistName: name, songs });
  const start = (list: SongRowSong[], shuffle = false) => {
    const index = playIndex(list, (song) => store?.status(song) ?? "unavailable");
    if (index < 0) return;
    store?.play(list, index, context);
    // Play and shuffle keep going: the rest of the catalog is acquired and queued as the listener goes.
    actions?.continueArtist({ artistId: context.artistId, queued: list.slice(index), shuffle });
  };
  const items = (): ActionMenuItem[] => {
    const ready = songs.flatMap((song) => song.videoId ? [store?.getSnapshot().entries[song.videoId]?.playable].filter((item) => !!item) : []);
    return [
      { label: "Play next", disabled: !ready.length || !player?.ready, onSelect: () => { void player?.enqueue(ready, true).then((added) => { if (added) showToast(`Playing ${name} next`); }); } },
      { label: "Add to queue", disabled: !ready.length || !player?.ready, onSelect: () => { void player?.enqueue(ready).then((added) => { if (added) showToast(`Added ${name} to your queue`); }); } },
      ...(canRadio(context.artistId) ? [{ label: "Start artist radio", disabled: !actions || !player?.ready, onSelect: () => radio() }] : []),
      shareItem(name, artistPageHref(context.artistId), showToast),
    ];
  };
  const more = useActionMenu(name, items);
  return <div className="mb-8 flex items-center gap-3">
    <CollectionPlayButton label={name} songs={songs} onPlay={() => start(songs)} />
    <button type="button" aria-label={`Shuffle ${name}`} disabled={!store || !player?.ready || !songs.length}
      onClick={() => start(getShuffleMode() === "spread" ? spreadShuffled(songs, (song) => song.album ?? "") : shuffled(songs), true)} className={shuffleButton}><Shuffle className="size-6" aria-hidden /></button>
    {canFollow(context.artistId) && <button type="button" aria-pressed={following} onClick={() => followActions()[0]?.onSelect()}
      className="min-h-9 rounded-full border border-fg/40 px-4 text-sm font-semibold hover:border-fg focus-visible:outline-2 focus-visible:outline-mint">
      {following ? "Following" : "Follow"}</button>}
    {more.trigger({ className: "sm:opacity-100" })}
    {more.menu}
  </div>;
}

/** Play/Shuffle for an artist that exists only in the library. */
function LibraryActions({ name, library }: { name: string; library: LibraryArtist }) {
  const player = usePlayer();
  const collection: PlayerCollection = { kind: "artist", id: library.id };
  const disabled = !player?.ready || player.busy || !library.songs.length;
  return <div className="mb-8 flex items-center gap-3">
    <button type="button" aria-label={`Play ${name}`} aria-busy={player?.busy || undefined} disabled={disabled}
      onClick={() => player?.command({ action: "collection", collection, shuffle: false })}
      className="grid size-14 place-items-center rounded-full bg-mint text-mint-ink shadow-floating transition-transform hover:scale-105 hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:cursor-not-allowed disabled:opacity-40">
      <Play className="size-6 fill-current" aria-hidden /></button>
    <button type="button" aria-label={`Shuffle ${name}`} disabled={disabled}
      onClick={() => player?.command({ action: "collection", collection, shuffle: true })} className={shuffleButton}><Shuffle className="size-6" aria-hidden /></button>
  </div>;
}

export type SongsState = { songs?: SongRowSong[]; error?: string } | null;

/**
 * The one artist layout. With a catalog artist it shows Popular, the listener's library copy, every catalog song,
 * releases and related artists; with only a library artist it shows the library's songs and albums.
 */
export function ArtistView({ artist, library, allSongs, onRetrySongs }: {
  artist: YtArtist | null; library: LibraryArtist | null; allSongs: SongsState; onRetrySongs?: () => void;
}) {
  const store = useImportStore();
  const [expanded, setExpanded] = useState(false);
  const popular = useMemo(() => (artist?.items ?? []).filter((item) => item.kind === "song").map(songFromArtistItem), [artist]);
  const all = allSongs?.songs;
  useEffect(() => { if (popular.length) store?.seed(popular); }, [store, popular]);
  useEffect(() => { if (all?.length) store?.seed(all); }, [store, all]);
  const librarySongs = library?.songs.length ? library.songTotal : 0;
  if (!artist) {
    if (!library) return null;
    return <div className="artwork-page mx-auto max-w-[100rem]">
      <PageArt src={library.thumb} />
      <BackButton />
      <Hero name={library.name} thumbnail={library.thumb} librarySongs={librarySongs} anchor="section-all-songs" />
      <LibraryActions name={library.name} library={library} />
      {library.songs.length > 0 && <Section title="All songs"><LibrarySongs library={library} filterable /></Section>}
      {library.albums.length > 0 && <LibraryAlbums albums={library.albums} />}
      <ArtistParts name={library.name} />
      {!library.songs.length && !library.albums.length && <p className="py-8 text-muted">Nothing from this artist is in your library yet.</p>}
    </div>;
  }
  const context = { artistId: artist.browse_id };
  const albums = artist.items.filter((item) => item.kind === "album");
  const related = artist.items.filter((item) => item.kind === "artist" && item.provider_id !== artist.browse_id);
  const longest = all && all.length > popular.length ? all : popular;
  const popularRows = expanded ? longest.slice(0, POPULAR_EXPANDED) : popular.slice(0, POPULAR);
  const playable = all?.length ? all : popular;
  return <div className="artwork-page mx-auto max-w-[100rem]">
    <PageArt src={artist.thumbnail_url ?? library?.thumb} />
    <BackButton />
    <Hero name={artist.name} playedAs={library?.name} thumbnail={artist.thumbnail_url ?? library?.thumb ?? null} librarySongs={librarySongs} anchor="section-in-your-library" />
    {playable.length > 0 ? <CatalogActions name={artist.name} songs={playable} context={context} thumbnail={artist.thumbnail_url} />
      : library?.songs.length ? <LibraryActions name={artist.name} library={library} /> : null}
    {popular.length > 0 && <Section title="Popular">
      <ol>{popularRows.map((song, index) => <SongRow key={`${song.videoId ?? "row"}:${index}`} songs={popularRows} index={index} context={context} number={index + 1} showAlbum />)}</ol>
      {longest.length > POPULAR && <button type="button" aria-expanded={expanded} onClick={() => setExpanded((value) => !value)}
        className="mt-2 min-h-11 px-2 text-sm font-semibold text-muted hover:text-fg">{expanded ? "Show less" : "See more"}</button>}
    </Section>}
    {library && library.songs.length > 0 && <Section title="In your library"><LibrarySongs library={library} filterable={false} /></Section>}
    <Section title="All songs">
      {!allSongs ? <RowSkeleton label="Loading all songs…" />
        : allSongs.error ? <div role="alert" className="py-4">
          <p className="max-w-prose text-warn">{allSongs.error}</p>
          {onRetrySongs && <button type="button" onClick={onRetrySongs} className="mt-3 min-h-11 rounded-full bg-elevated px-5 font-semibold hover:bg-hover">Try again</button>}
        </div>
        : all?.length ? <AllSongs songs={all} context={context} />
        : <p className="px-2 py-4 text-muted">No songs to show for this artist.</p>}
    </Section>
    {albums.length > 0 && <AlbumsAndSingles artistId={artist.browse_id} albums={albums} libraryAlbums={library?.albums ?? []} />}
    <ArtistParts name={artist.name} />
    {related.length > 0 && <RelatedArtists related={related} />}
    {artist.description && <Section title="About"><p className="max-w-prose px-2 text-sm leading-relaxed whitespace-pre-line text-muted">{artist.description}</p></Section>}
    {artist.origin && <OriginLine origin={artist.origin} />}
  </div>;
}

const loadSongs = (id: string, signal: AbortSignal) => loadArtistSongs(id, signal);
const loadLibrary = (id: string, signal: AbortSignal) => loadLibraryArtist(id, signal);

function useArtistSongs(id: string | null, retry: number): SongsState {
  const loaded = useLoaded<YtArtistSongs>(id, loadSongs, retry);
  return useMemo(() => !loaded ? null : loaded.value ? { songs: loaded.value.songs.map(songFromArtistItem) }
    : { error: loaded.error ?? "This artist’s songs could not load." }, [loaded]);
}

/** Catalog artist page (`/app/artist/{UC…}`), also used in place for linked library artists. */
export function BrowserArtistPage({ id, libraryId }: { id: string; libraryId?: string }) {
  const [retry, setRetry] = useState(0);
  const [songsRetry, setSongsRetry] = useState(0);
  const loaded = useLoaded<YtArtist>(id, loadArtist, retry);
  const allSongs = useArtistSongs(id, songsRetry);
  const artist = loaded?.value ?? null;
  const libraryKey = libraryId ?? (artist ? artistPlayerId(artist.name) : null);
  const library = useLoaded<LibraryArtist>(libraryKey, loadLibrary, 0);
  if (!loaded) return <><BackButton /><Skeleton round label="Loading artist…" /></>;
  if (!artist) {
    // A linked library artist still has its own songs when the catalog is unreachable.
    if (library?.value && (library.value.songs.length || library.value.albums.length)) return <>
      <div role="alert" className="mb-4 flex flex-wrap items-center gap-3 text-sm text-warn">
        <span>More from this artist couldn’t load.</span>
        <button type="button" onClick={() => setRetry((value) => value + 1)} className="min-h-11 rounded-full bg-elevated px-4 font-semibold text-fg hover:bg-hover">Try again</button>
      </div>
      <ArtistView artist={null} library={library.value} allSongs={null} />
    </>;
    return <><BackButton /><LoadError message={loaded.error ?? "This artist could not load."} onRetry={() => setRetry((value) => value + 1)} /></>;
  }
  return <ArtistView artist={artist} library={library?.value ?? null} allSongs={allSongs} onRetrySongs={() => setSongsRetry((value) => value + 1)} />;
}

const loadLink = (name: string, signal: AbortSignal) => loadLibraryArtistLink(name, signal);

/**
 * Library artist route (`/app/library/artists/{ar_…}`): renders the catalog artist page in place when the
 * library name links to one, otherwise the same layout from library data alone.
 */
export function LibraryArtistPage({ id }: { id: string }) {
  const name = collectionIdentity(id)?.artist ?? null;
  const [retry, setRetry] = useState(0);
  const link = useLoaded<string | null>(name, loadLink, 0);
  const browseId = link?.value ?? null;
  const library = useLoaded<LibraryArtist>(link && !browseId ? id : null, loadLibrary, retry);
  if (!name || !id.startsWith("ar_")) return <div role="alert" className="py-12">
    <h1 className="text-3xl font-bold">This artist link isn’t valid.</h1>
    <Link href="/app/library" className="mt-4 inline-block text-mint underline">Open your library</Link>
  </div>;
  if (!link) return <><BackButton /><Skeleton round label="Loading artist…" /></>;
  if (browseId) return <BrowserArtistPage key={browseId} id={browseId} libraryId={id} />;
  if (!library) return <><BackButton /><Skeleton round label="Loading artist…" /></>;
  if (!library.value) return <><BackButton /><LoadError message={library.error ?? "This artist could not load."} onRetry={() => setRetry((value) => value + 1)} /></>;
  return <ArtistView artist={null} library={library.value} allSongs={null} />;
}
