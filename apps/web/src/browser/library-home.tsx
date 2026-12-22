import { FeatureTiles } from "./features/places";
import React, { useEffect, useMemo, useState } from "react";
import { Disc3, Heart, LayoutGrid, List, ListMusic, Pin, Play, Plus, Search, Sparkles, UserRound, Users, X } from "lucide-react";
import { Artwork, PlaylistCover } from "@/components/artwork";
import { useActionMenu } from "@/components/app/action-menu";
import { usePlayer } from "@/components/app/player";
import { Skeleton } from "@/components/ui/primitives";
import { lastMusic, musicRequest, type CollectionList } from "@/lib/music-client";
import { useBrowserActions } from "@/lib/browser-actions";
import { useBlends } from "./blend-store";
import { BlendCover } from "./blend-ui";
import { CreateBlendButton } from "./blend-pages";
import { albumStore } from "./album-saves";
import { libraryEntries, libraryFilters, type RailEntry } from "./library-rail";
import { followStore } from "./artist-follows";
import { stationStore } from "./stations-api";
import { sortLibrary, type LibraryFilter, type LibrarySort, type PinKind } from "@mint/client/library";
import { MintCover } from "@/components/app/mint-cover";
import Link from "./link";
import { navigate } from "./navigation";
import { errorMessage as message, pillButton as button, RenameDialog, usePlaylistMenu } from "./playlist-actions";
import { useItemMenu } from "./library-menu";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useToast } from "@/components/ui/toast";

type Playlist = CollectionList["collections"][number];
type Layout = "grid" | "list";

const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
const layoutKey = "mint:library-layout";

/** `last` is what it showed the time before. */
export function useLive<T>(load: () => Promise<T>, last?: () => T | undefined) {
  const [data, setData] = useState<T | null>(() => last?.() ?? null);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    let active = true;
    let sequence = 0;
    const run = () => {
      const request = ++sequence;
      void load().then((result) => { if (active && request === sequence) { setData(result); setError(""); } })
        .catch((failure: unknown) => { if (active && request === sequence) setError(message(failure)); });
    };
    run();
    window.addEventListener("mint:music-changed", run);
    return () => { active = false; window.removeEventListener("mint:music-changed", run); };
    // `load` is a fresh closure each render; `retry` says when to reload.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [retry]);
  return { data, error, retry: () => setRetry((value) => value + 1) };
}

/** Saved albums and followed artists are extras: if they fail, playlists still show. */
function useExtras() {
  useBrowserActions();
  useEffect(() => { void albumStore.load(); void followStore.load(); void stationStore.load(); }, []);
  return { albums: albumStore.list(), artists: followStore.list(), stations: stationStore.saved() };
}

export function LibraryHome() {
  const { data, error, retry } = useLive(() => musicRequest<CollectionList>("collections"), () => lastMusic("collections"));
  const { albums, artists, stations } = useExtras();
  const { blends } = useBlends();
  const { showToast } = useToast();
  const [filter, setFilter] = useState<LibraryFilter>("all");
  const [sort, setSort] = useState<LibrarySort>("recent");
  const [query, setQuery] = useState("");
  const [folderId, setFolderId] = useState("");
  const [layout, setLayout] = useState<Layout>(() => (typeof window !== "undefined" && window.localStorage.getItem(layoutKey) === "list" ? "list" : "grid"));
  const [busy, setBusy] = useState(false);
  const setLayoutPersisted = (next: Layout) => { setLayout(next); try { window.localStorage.setItem(layoutKey, next); } catch { /* storage unavailable */ } };
  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    try { await action(); } catch (failure) { showToast(message(failure), "error"); } finally { setBusy(false); }
  };

  const folders = data?.folders ?? [];
  const folder = filter === "playlists" ? folders.find(({ id }) => id === folderId) : undefined;
  const all = useMemo(() => libraryEntries({ playlists: (data?.collections ?? []).filter((playlist) => !folder || playlist.folderId === folder.id), pins: data?.pins, blends, albums, stations, artists }), [data, blends, albums, artists, stations, folder]);
  const entries = useMemo(() => sortLibrary(all, filter, sort, query), [all, filter, sort, query]);

  const filters = [{ id: "all" as const, label: "All" }, ...libraryFilters(all)];
  const counts = { playlists: data?.collections.length ?? 0, albums: albums.length, artists: artists.length };
  const showLiked = !folder && (filter === "all" || filter === "playlists") && (!query.trim() || "liked songs".includes(query.trim().toLowerCase()));

  return <section className="mx-auto max-w-6xl" aria-labelledby="library-title">
    <header className="relative mb-6 overflow-hidden rounded-3xl border border-line/50 bg-surface p-5 sm:p-8">
      <div aria-hidden className="pointer-events-none absolute -right-16 -top-24 size-72 rounded-full bg-mint/15 blur-3xl" />
      <div className="relative flex flex-wrap items-end justify-between gap-4">
        <div>
          <p className="text-xs font-bold uppercase tracking-widest text-mint">Your Library</p>
          <h1 id="library-title" className="mt-1 text-3xl font-extrabold tracking-tight sm:text-5xl">Everything you love</h1>
          <p className="mt-2 text-sm text-muted">
            {data ? `${counts.playlists} ${counts.playlists === 1 ? "playlist" : "playlists"} · ${counts.albums} ${counts.albums === 1 ? "album" : "albums"} · ${counts.artists} ${counts.artists === 1 ? "artist" : "artists"}` : "Loading your library…"}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
        <button type="button" onClick={() => navigate("/app/collection/new")}
          className={`ui-primary inline-flex min-h-11 items-center gap-2 rounded-full bg-mint px-5 text-sm font-bold text-mint-ink hover:bg-mint-strong disabled:opacity-40 ${focus}`}>
          <Plus className="size-4" aria-hidden />Create playlist
        </button>
        <CreateBlendButton />
        </div>
      </div>
    </header>

    {!!data?.invitations.length && <section aria-label="Playlist invitations" className="mb-6 grid gap-2">
      {data.invitations.map((invite) => <div key={invite.id} className="flex flex-wrap items-center gap-3 rounded-2xl border border-mint/30 bg-mint/10 p-3">
        <Users className="size-5 text-mint" aria-hidden />
        <p className="min-w-0 flex-1 text-sm"><strong>{invite.owner}</strong> invited you to edit <strong>{invite.title}</strong></p>
        {([true, false] as const).map((accept) => <button key={String(accept)} type="button" disabled={busy}
          className={accept ? `inline-flex min-h-11 items-center rounded-full bg-mint px-4 text-sm font-bold text-mint-ink disabled:opacity-40 ${focus}` : button}
          onClick={() => void run(() => musicRequest(`collections/${encodeURIComponent(invite.id)}/invitation`, "POST", { accept }).then(() => undefined))}>
          {accept ? "Join" : "Decline"}
        </button>)}
      </div>)}
    </section>}

    <div className="sticky top-2 z-10 mb-5 flex flex-wrap items-center gap-2 rounded-2xl border border-line/50 bg-surface/85 p-2 backdrop-blur">
      <div role="group" aria-label="Filter library" className="flex flex-wrap gap-2">
        {filters.map(({ id, label }) => <button key={id} type="button" aria-pressed={filter === id} onClick={() => setFilter(id)}
          className={`min-h-10 rounded-full px-4 text-sm font-semibold transition-colors ${filter === id ? "bg-fg text-bg" : "bg-elevated hover:bg-hover"} ${focus}`}>{label}</button>)}
      </div>
      <div className="ml-auto flex items-center gap-2 max-sm:w-full">
        <label className="relative max-sm:min-w-0 max-sm:flex-1">
          <span className="sr-only">Search your library</span>
          <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
          <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Search"
            className={`h-10 w-full rounded-full bg-elevated pl-9 ${query ? "pr-8" : "pr-1"} text-sm placeholder:text-muted sm:w-56 ${focus}`} />
          {query && <button type="button" aria-label="Clear search" onClick={() => setQuery("")} className="absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-fg"><X className="size-4" aria-hidden /></button>}
        </label>
        <select aria-label="Sort library" value={sort} onChange={(event) => setSort(event.target.value as LibrarySort)} className={`h-10 rounded-full bg-elevated px-3 text-sm ${focus}`}>
          <option value="recent">Recents</option><option value="alpha">A–Z</option>
        </select>
        <div role="group" aria-label="Layout" className="flex rounded-full bg-elevated p-0.5">
          {([["grid", LayoutGrid, "Grid view"], ["list", List, "List view"]] as const).map(([id, Icon, label]) => <button key={id} type="button" aria-label={label} aria-pressed={layout === id}
            onClick={() => setLayoutPersisted(id)} className={`grid size-9 place-items-center rounded-full ${layout === id ? "bg-fg text-bg" : "text-muted hover:text-fg"} ${focus}`}><Icon className="size-4" aria-hidden /></button>)}
        </div>
      </div>
    </div>

    {filter === "playlists" && !!folders.length && <div className="mb-5 flex flex-wrap items-center gap-2">
      <div role="group" aria-label="Folders" className="flex flex-wrap gap-2">
        {folders.map(({ id, title }) => <button key={id} type="button" aria-pressed={folder?.id === id} onClick={() => setFolderId(folder?.id === id ? "" : id)}
          className={`min-h-10 max-w-60 truncate rounded-full px-4 text-sm font-semibold transition-colors ${folder?.id === id ? "bg-fg text-bg" : "bg-elevated hover:bg-hover"} ${focus}`}>{title}</button>)}
      </div>
      {folder && <FolderMenu key={folder.id} folder={folder} />}
    </div>}

    {error && <div role="alert" className="mb-4 text-sm text-warn">{error}<button type="button" className="ml-2 underline" onClick={retry}>Try again</button></div>}
    {!data ? !error && <LibrarySkeleton layout={layout} /> : <>
      <ul aria-label="Your library" className={layout === "grid" ? "grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6" : "grid gap-1"}>
        {showLiked && <li><LikedCard layout={layout} /></li>}
        {showLiked && <FeatureTiles grid={layout === "grid"} />}
        {entries.map((entry) => <li key={entry.key} className="min-w-0"><LibraryCard entry={entry} layout={layout} /></li>)}
      </ul>
      {!entries.length && !showLiked && <div className="grid place-items-center gap-3 rounded-3xl border border-dashed border-line/60 py-16 text-center">
        <Sparkles className="size-8 text-mint" aria-hidden />
        <p className="font-semibold">{query ? `Nothing matches “${query}”` : folder ? "This folder is empty" : "Nothing here yet"}</p>
        <p className="max-w-sm text-sm text-muted">{query ? "Try a different search or filter." : folder ? "Open a playlist’s menu and choose Move to folder." : "Create a playlist, save an album, or follow an artist to fill your library."}</p>
        {query ? <button type="button" className={button} onClick={() => { setQuery(""); setFilter("all"); }}>Clear filters</button>
          : folder ? <button type="button" className={button} onClick={() => setFolderId("")}>Show all playlists</button> : <Link href="/app/search" className={`inline-flex min-h-11 items-center rounded-full bg-mint px-5 text-sm font-bold text-mint-ink ${focus}`}>Find music</Link>}
      </div>}
    </>}
  </section>;
}

function LikedCard({ layout }: { layout: Layout }) {
  const art = <span className="liked-sleeve grid place-items-center rounded-xl" aria-hidden><Heart className="size-9 fill-current" /></span>;
  return <Link href="/app/collection?tab=likes" className={`group flex rounded-2xl p-2 transition-colors hover:bg-hover ${layout === "grid" ? "flex-col gap-2" : "items-center gap-3"} ${focus}`}>
    <span className={`${layout === "grid" ? "aspect-square w-full" : "size-14 shrink-0"} [&>span]:size-full`}>{art}</span>
    <span className="min-w-0"><span className="block truncate text-sm font-semibold">Liked Songs</span><span className="block truncate text-xs text-muted">Playlist · Your favorites</span></span>
  </Link>;
}

function LibraryCard({ entry, layout }: { entry: RailEntry; layout: Layout }) {
  if (entry.playlist) return <PlaylistCard entry={entry} playlist={entry.playlist} layout={layout} />;
  return <ItemCard entry={entry} kind={entry.kind as PinKind} layout={layout} />;
}

/** Rename and delete for the open folder. */
function FolderMenu({ folder }: { folder: CollectionList["folders"][number] }) {
  const [dialog, setDialog] = useState<"rename" | "delete" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const close = () => { setDialog(null); setError(""); };
  const actions = useActionMenu(folder.title, [
    { label: "Rename folder", onSelect: () => setDialog("rename") },
    { label: "Delete folder", onSelect: () => setDialog("delete"), danger: true },
  ]);
  const save = async (method: string, data?: unknown) => {
    setBusy(true); setError("");
    try { await musicRequest(`folders/${encodeURIComponent(folder.id)}`, method, data); close(); } catch (failure) { setError(message(failure)); } finally { setBusy(false); }
  };
  return <>
    {actions.trigger({ className: "sm:opacity-100" })}{actions.menu}
    {dialog === "rename" && <RenameDialog heading="Rename folder" title={folder.title} maxLength={100} busy={busy} error={error} onClose={close} onSave={(title) => void save("PATCH", { title })} />}
    <ConfirmDialog open={dialog === "delete"} onOpenChange={(open) => { if (!open) close(); }} busy={busy} title={`Delete ${folder.title}?`} confirmLabel="Delete"
      description={<>Its playlists stay in your library.{error && <span role="alert" className="mt-2 block text-warn">{error}</span>}</>} onConfirm={() => save("DELETE")} />
  </>;
}

function Cover({ entry, layout }: { entry: RailEntry; layout: Layout }) {
  if (entry.kind === "blend") return <BlendCover members={entry.members ?? []} className={`rounded-xl shadow-raised ${layout === "grid" ? "aspect-square w-full" : "size-14"}`} />;
  if (entry.cover) return <MintCover cover={entry.cover} className={`rounded-xl! shadow-raised ${layout === "grid" ? "w-full" : "size-14 shrink-0"}`} />;
  const Icon = entry.kind === "artist" ? UserRound : Disc3;
  const shape = entry.kind === "artist" ? "rounded-full" : "rounded-xl";
  const size = layout === "grid" ? "aspect-square w-full" : "size-14 shrink-0";
  if (entry.covers) return <PlaylistCover urls={entry.covers} icon={<ListMusic className="size-8" />} className={`rounded-xl! shadow-raised ${size}`} />;
  return <span className={`relative block overflow-hidden bg-elevated shadow-raised ${shape} ${size}`}>
    {entry.artworkUrl ? <Artwork track={{ artworkUrl: entry.artworkUrl }} className="size-full" />
      : <span className="grid size-full place-items-center text-muted" aria-hidden><Icon className="size-8" /></span>}
  </span>;
}

function CardBody({ entry, layout, extra }: { entry: RailEntry; layout: Layout; extra?: React.ReactNode }) {
  return <div className="group relative rounded-2xl p-2 transition-colors hover:bg-hover focus-within:bg-hover motion-reduce:transition-none">
    <Link href={entry.href} className={`flex rounded-xl ${layout === "grid" ? `flex-col gap-2 ${entry.kind === "artist" ? "items-center text-center" : ""}` : "items-center gap-3 pr-24"} ${focus}`}>
      <Cover entry={entry} layout={layout} />
      <span className="min-w-0 max-w-full"><span className="block truncate text-sm font-semibold">{entry.title}</span><span className="block truncate text-xs text-muted">{entry.pinned && <><Pin className="mr-1 inline size-3" aria-hidden /><span className="sr-only">Pinned. </span></>}{entry.subtitle}</span></span>
    </Link>
    {extra}
  </div>;
}

const moreClass = (layout: Layout) => layout === "grid" ? "absolute right-3 top-3 z-10 size-9! bg-bg/70 text-fg backdrop-blur-sm" : "absolute right-2 top-1/2 z-10 size-9! -translate-y-1/2";

function ItemCard({ entry, kind, layout }: { entry: RailEntry; kind: PinKind; layout: Layout }) {
  const { items, dialogs } = useItemMenu({ kind, id: entry.id, title: entry.title, pinned: entry.pinned });
  const actions = useActionMenu(entry.title, items);
  return <div {...actions.targetProps}>
    <CardBody entry={entry} layout={layout} extra={<>{actions.trigger({ className: moreClass(layout) })}{actions.menu}{dialogs}</>} />
  </div>;
}

function PlaylistCard({ entry, playlist, layout }: { entry: RailEntry; playlist: Playlist; layout: Layout }) {
  const player = usePlayer();
  const { items, dialogs } = usePlaylistMenu(playlist);
  const actions = useActionMenu(playlist.title, items);
  const play = <button type="button" aria-label={`Play ${playlist.title}`} disabled={!player?.ready}
    onClick={() => player?.command({ action: "collection", collection: { kind: "playlist", id: playlist.id }, shuffle: false })}
    className={`absolute grid size-11 place-items-center rounded-full bg-mint text-mint-ink shadow-lg transition focus-visible:outline-2 focus-visible:outline-fg disabled:hidden motion-reduce:transition-none ${layout === "grid"
      ? "bottom-16 right-4 translate-y-1 opacity-0 group-hover:translate-y-0 group-hover:opacity-100 focus-visible:translate-y-0 focus-visible:opacity-100"
      : "right-12 top-1/2 -translate-y-1/2 opacity-0 group-hover:opacity-100 focus-visible:opacity-100"}`}>
    <Play className="size-5 fill-current" aria-hidden />
  </button>;
  return <div {...actions.targetProps}>
    <CardBody entry={entry} layout={layout} extra={<>
      {play}
      {actions.trigger({ className: moreClass(layout) })}
      {actions.menu}{dialogs}
    </>} />
  </div>;
}

function LibrarySkeleton({ layout }: { layout: Layout }) {
  return <div role="status" aria-label="Loading your library" className={layout === "grid" ? "grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6" : "grid gap-1"}>
    {Array.from({ length: 10 }, (_, index) => <div key={index} className={`p-2 ${layout === "grid" ? "grid gap-2" : "flex items-center gap-3"}`}>
      <Skeleton className={layout === "grid" ? "aspect-square w-full rounded-xl" : "size-14 rounded-xl"} />
      <div className="grid flex-1 gap-1.5"><Skeleton className="h-3.5 w-3/4 rounded" /><Skeleton className="h-3 w-1/2 rounded" /></div>
    </div>)}
  </div>;
}
