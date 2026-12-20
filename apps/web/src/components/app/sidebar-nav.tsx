"use client";

import { pictureUrl } from "@mint/client/picture";
import { useMyPhoto } from "@/browser/people";
import clsx from "clsx";
import { ArrowLeft, Blend, Blocks, Cpu, CreditCard, Disc3, Flag, Gift, Home, KeyRound, Library, LifeBuoy, ListChecks, ListMusic, HeartPulse, Pin, Plus, Radio, Search, ShieldCheck, Sparkles, UserRound, Users, Waves, Waypoints, X } from "lucide-react";
import Link from "@/browser/link";
import { usePathname, useRouter, useSearchParams } from "@/browser/navigation";
import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Artwork, PlaylistCover } from "@/components/artwork";
import { Logo } from "@/components/logo";
import { Badge } from "@/components/ui/primitives";
import { isAdminWorkspace, isAppDestinationActive, listeningDestinations, resolveManageTab } from "@/lib/app-routes";
import { musicRequest, type CollectionList } from "@/lib/music-client";
import { useRealtime } from "../realtime";
import { albumStore } from "@/browser/album-saves";
import { useSources } from "@/browser/sources";
import { followStore } from "@/browser/artist-follows";
import { stationStore } from "@/browser/stations-api";
import { MintCover } from "./mint-cover";
import { Clock } from "@/browser/look-parts";
import { useTheme } from "@/lib/theme";
import { useBlends } from "@/browser/blend-store";
import { BlendCover, useCreateBlend } from "@/browser/blend-ui";
import { libraryEntries, libraryFilters, type RailEntry } from "@/browser/library-rail";
import { sortLibrary, type LibraryFilter, type LibrarySort, type PinKind } from "@mint/client/library";
import { useBrowserActions } from "@/lib/browser-actions";
import { usePlaylistMenu } from "@/browser/playlist-actions";
import { useItemMenu } from "@/browser/library-menu";
import { appPath } from "@mint/client/app-page";
import { mainPlaces } from "@mint/client/features";
import { useFeatures } from "@/browser/features/api";
import { FeatureGlyph } from "@/browser/features/icons";
import { FeaturePlaces } from "@/browser/features/places";
import { useActionMenu, type ActionMenuItem } from "./action-menu";

interface Props {
  isAdmin: boolean;
  pendingRequests: number;
  controlledPendingRequests?: number;
  playlistsAvailable?: boolean;
  accountName?: string;
  activity?: React.ReactNode;
  /** Opens the assistant, on a Mint that has one. */ ask?: React.ReactNode;
}

export class PendingRequestsCounter {
  private revision = 0;
  private request = 0;
  private disposed = false;
  private controller: AbortController | null = null;

  constructor(
    private readonly isAdmin: boolean,
    private readonly publish: (result: { count: number | null; error: boolean }) => void,
    private readonly fetcher: typeof fetch = fetch,
  ) {}

  receive(value: unknown) {
    if (!this.isAdmin || this.disposed || !Number.isSafeInteger(value) || (value as number) < 0) return;
    this.revision++;
    this.publish({ count: value as number, error: false });
  }

  async load() {
    if (!this.isAdmin || this.disposed) return;
    this.controller?.abort();
    const controller = new AbortController();
    this.controller = controller;
    const request = ++this.request;
    // A realtime update received during this request is newer than its snapshot.
    const revision = this.revision;
    try {
      const fetcher = this.fetcher;
      const response = await fetcher("/api/admin/accounts?status=pending&limit=1", {
        credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error",
        signal: AbortSignal.any([controller.signal, AbortSignal.timeout(30_000)]),
      });
      if (!response.ok || !response.headers.get("content-type")?.toLowerCase().includes("application/json")) throw new Error();
      const body: unknown = await response.json();
      const pending = typeof body === "object" && body !== null && "pending" in body ? body.pending : null;
      if (!Number.isSafeInteger(pending) || (pending as number) < 0) throw new Error();
      if (!this.disposed && request === this.request && revision === this.revision) {
        this.publish({ count: pending as number, error: false });
      }
    } catch {
      if (!this.disposed && request === this.request && revision === this.revision) {
        this.publish({ count: null, error: true });
      }
    }
  }

  dispose() {
    this.disposed = true;
    this.controller?.abort();
  }
}

function RailRow({ entry, path }: { entry: RailEntry; path: string }) {
  return entry.playlist ? <PlaylistRow entry={entry} playlist={entry.playlist} path={path} /> : <ItemRow entry={entry} kind={entry.kind as PinKind} path={path} />;
}

/** Right-click or Shift+F10 opens the same menu as on its tile. */
function PlaylistRow({ entry, playlist, path }: { entry: RailEntry; playlist: CollectionList["collections"][number]; path: string }) {
  const { items, dialogs } = usePlaylistMenu(playlist);
  return <RailLink entry={entry} path={path} items={items} dialogs={dialogs} />;
}
function ItemRow({ entry, kind, path }: { entry: RailEntry; kind: PinKind; path: string }) {
  const { items, dialogs } = useItemMenu({ kind, id: entry.id, title: entry.title, pinned: entry.pinned });
  return <RailLink entry={entry} path={path} items={items} dialogs={dialogs} />;
}

function RailLink({ entry, path, items, dialogs }: { entry: RailEntry; path: string; items: ActionMenuItem[]; dialogs: React.ReactNode }) {
  const artist = entry.kind === "artist";
  const active = path === entry.href.split("?")[0];
  const Icon = artist ? UserRound : Disc3;
  const actions = useActionMenu(entry.title, items);
  return <li {...actions.targetProps}>
    <Link href={entry.href} aria-label={entry.playlist ? entry.title : `${entry.title}, ${entry.subtitle}`} title={entry.title} aria-current={active ? "page" : undefined}
      className={clsx("flex min-h-14 min-w-0 items-center justify-center gap-3 rounded-lg px-2 py-2 lg:justify-start",
        active ? "bg-elevated text-fg" : "text-muted hover:bg-surface hover:text-fg")}>
      {entry.covers ? <PlaylistCover urls={entry.covers} icon={entry.playlist?.rules ? <Sparkles className="size-5" /> : <ListMusic className="size-5" />} className="size-10 rounded-none" />
        : entry.cover ? <MintCover cover={entry.cover} className="size-10 shrink-0 rounded-none!" />
        : entry.kind === "blend" ? <BlendCover members={entry.members ?? []} className="size-10 rounded-md" />
        : entry.artworkUrl ? <Artwork track={{ artworkUrl: entry.artworkUrl }} className={clsx("size-10", artist ? "rounded-full" : "rounded-none")} />
        : <span className={clsx("grid size-10 shrink-0 place-items-center bg-elevated", artist && "rounded-full")}><Icon className="size-5" aria-hidden /></span>}
      <span className="hidden min-w-0 flex-1 lg:block">
        <span className="block truncate text-sm font-semibold">{entry.title}</span>
        <span className="flex items-center gap-1.5 text-xs text-muted">
          {entry.pinned && <Pinned />}<span className="truncate">{entry.subtitle}</span>
        </span>
      </span>
    </Link>
    {actions.menu}{dialogs}
  </li>;
}

const Pinned = () => <><Pin className="size-3 shrink-0" aria-hidden /><span className="sr-only">Pinned. </span></>;

function SidebarPlaylists({ available = true }: { available?: boolean }) {
  const path = usePathname();
  const { catalog } = useSources();
  const [playlists, setPlaylists] = useState<CollectionList["collections"]>([]);
  const [pins, setPins] = useState<CollectionList["pins"]>();
  const [error, setError] = useState(false);
  const [retry, setRetry] = useState(0);
  const [filter, setFilter] = useState<LibraryFilter>("all");
  const [sort, setSort] = useState<LibrarySort>("recent");
  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  // Saved albums and followed artists live in browser stores that announce changes through this hook.
  useBrowserActions();
  useEffect(() => {
    if (!available) return;
    void albumStore.load();
    void followStore.load();
    void stationStore.load();
  }, [available]);
  useEffect(() => {
    if (!available) return;
    let active = true;
    let latest = 0;
    const refresh = async () => {
      if (document.visibilityState === "hidden") return;
      // A change while a list is on its way makes that list old.
      const mine = ++latest;
      try {
        const result = await musicRequest<CollectionList>("collections");
        if (active && mine === latest) {
          setPlaylists(result.collections);
          setPins(result.pins);
          setError(false);
        }
      } catch {
        if (active && mine === latest) setError(true);
      }
    };
    void refresh();
    // Collection mutations have no realtime event; refresh on navigation, and now and then for changes made elsewhere.
    const timer = window.setInterval(() => void refresh(), 60_000);
    const onVisible = () => void refresh();
    window.addEventListener("focus", onVisible);
    window.addEventListener("mint:music-changed", onVisible);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      active = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", onVisible);
      window.removeEventListener("mint:music-changed", onVisible);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [path, retry, available]);

  const { blends } = useBlends(available);
  const all = libraryEntries({ playlists, pins, blends, albums: albumStore.list(), stations: stationStore.saved(), artists: followStore.list() });
  const entries = sortLibrary(all, filter, sort, query);
  const chip = (active: boolean) => clsx("min-h-8 shrink-0 rounded-full px-3 text-xs font-semibold focus-visible:outline-2 focus-visible:outline-mint",
    active ? "bg-fg text-bg" : "bg-elevated text-fg hover:bg-hover");

  return (
    <section className="mt-4 min-h-0 flex-1 overflow-y-auto overscroll-contain border-t border-line/60 px-2 pt-4 library-rail lg:px-3" aria-label="Your library">
      <div className="mb-3 flex flex-col items-stretch gap-1 lg:flex-row lg:items-center lg:gap-1.5">
        <Link href="/app/collection" aria-label="Your Library"
          className="flex min-h-11 flex-1 items-center justify-center gap-3 rounded-xl px-2 text-sm font-bold text-fg hover:text-mint lg:justify-start lg:px-2">
          <ListMusic className="size-5 shrink-0 lg:hidden" aria-hidden />
          <span className="hidden lg:inline">Your Library</span>
        </Link>
        {available && <><CreateBlendButton /><CreatePlaylistButton /></>}
      </div>
      {available && <div className="hidden lg:block">
        <div role="group" aria-label="Filter your library" className="[scrollbar-width:none] [&::-webkit-scrollbar]:hidden flex flex-nowrap items-center gap-1.5 overflow-x-auto px-1 pb-3">
          {libraryFilters(all).map(({ id, label }) => <button key={id} type="button" aria-pressed={filter === id} onClick={() => setFilter(filter === id ? "all" : id)} className={chip(filter === id)}>{label}</button>)}
        </div>
        <div className="flex items-center gap-1 px-1 pb-3">
          {searching
            ? <label className="relative min-w-0 flex-1">
                <span className="sr-only">Search your library</span>
                <input autoFocus type="search" value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Search library"
                  className="h-8 w-full rounded-full bg-elevated pl-3 pr-8 text-xs placeholder:text-muted focus-visible:outline-2 focus-visible:outline-mint" />
                <button type="button" aria-label="Close search" onClick={() => { setQuery(""); setSearching(false); }}
                  className="absolute right-1.5 top-1/2 -translate-y-1/2 text-muted hover:text-fg"><X className="size-4" aria-hidden /></button>
              </label>
            : <>
                <button type="button" aria-label="Search your library" title="Search your library" onClick={() => setSearching(true)}
                  className="grid size-8 place-items-center rounded-full text-muted hover:bg-surface hover:text-fg focus-visible:outline-2 focus-visible:outline-mint"><Search className="size-4" aria-hidden /></button>
                <select aria-label="Sort your library" value={sort} onChange={(event) => setSort(event.target.value as LibrarySort)}
                  className="ml-auto h-8 rounded-full bg-transparent px-2 text-xs font-semibold text-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-mint">
                  <option value="recent">Recents</option><option value="alpha">A–Z</option>
                </select>
              </>}
        </div>
      </div>}
      <ul className="space-y-0.5" aria-label="Your library">{entries.map((entry) => <RailRow key={entry.key} entry={entry} path={path} />)}</ul>
      {available && !error && entries.length === 0 && (filter !== "all" || query) && <p className="hidden px-4 py-2 text-xs text-muted lg:block">Nothing matches.</p>}
      {!available ? <p role="status" className="hidden px-4 py-2 text-xs text-muted lg:block">Playlists aren’t available in this browser yet.</p> : error ? (
        <div className="px-2 py-2 text-xs text-muted lg:px-4">
          <p role="status" className="sr-only lg:not-sr-only">Playlists couldn’t refresh.</p>
          <button type="button" aria-label="Retry loading playlists" onClick={() => setRetry((value) => value + 1)}
            className="min-h-11 w-full rounded-lg text-sm font-semibold hover:bg-hover">Retry</button>
        </div>
      ) : all.length === 0 && <p className="hidden px-4 py-2 text-xs text-muted lg:block">{catalog ? "Playlists you create, albums you save and artists you follow will appear here." : "Playlists you create and albums you save will appear here."}</p>}
    </section>
  );
}

/** Spotify-style "+": opens a draft playlist that only exists once its first song is added. */
function CreatePlaylistButton() {
  const router = useRouter();
  return <button type="button" aria-label="Create a new playlist" title="Create a new playlist"
    onClick={() => router.push("/app/collection/new")}
    className="mx-auto grid size-11 shrink-0 place-items-center rounded-full text-muted lg:size-9 hover:bg-surface hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-50 lg:mx-0">
    <Plus className="size-5" aria-hidden />
  </button>;
}

/** Starts a Blend: creates (or resumes) the pending one and opens its invite link. */
function CreateBlendButton() {
  const { create, busy } = useCreateBlend();
  return <button type="button" aria-label="Create a Blend" title="Create a Blend" disabled={busy} onClick={() => void create()}
    className="mx-auto grid size-11 shrink-0 place-items-center rounded-full text-muted lg:size-9 hover:bg-surface hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-50 lg:mx-0">
    <Blend className="size-5" aria-hidden />
  </button>;
}

const destinationIcons = { "/app": Home, "/app/search": Search, "/app/collection": Library };
const destinationWords = { "/app": "home", "/app/search": "search", "/app/collection": "library" } as const;
type Destination = { href: string; label: string; word: string; icon: (props: { className?: string; "aria-hidden"?: boolean }) => React.ReactNode };
const own: Destination[] = listeningDestinations.map((destination) => ({ ...destination, icon: destinationIcons[destination.href] as unknown as Destination["icon"], word: destinationWords[destination.href] }));
/** Mint's own places, with the main pages of plugins before Your Library. A theme can name them and draw their sign by the page's id. */
function useDestinations(): Destination[] {
  const features = useFeatures();
  return useMemo(() => [...own.slice(0, -1), ...mainPlaces(features).map(({ feature, page, name, icon }) => ({ href: appPath(feature.id, { page: page.id }), label: name, word: page.id, icon: ({ className }: { className?: string }) => <FeatureGlyph icon={icon} className={className} /> })), ...own.slice(-1)], [features]);
}

type AdminPlace = { href: string; tab: string; label: string; icon: (props: { className?: string; "aria-hidden"?: boolean }) => React.ReactNode; group: "People" | "Music" | "Operations" };
const adminDestinations = [
  { href: "/app/manage", tab: "requests", label: "Members", icon: Users, group: "People" },
  { href: "/app/manage?tab=reports", tab: "reports", label: "Reports", icon: Flag, group: "People" },
  { href: "/app/manage?tab=plans", tab: "plans", label: "Plans", icon: CreditCard, group: "People" },
  { href: "/app/manage?tab=help", tab: "help", label: "Help", icon: LifeBuoy, group: "People" },
  { href: "/app/manage?tab=stations", tab: "stations", label: "Stations", icon: Radio, group: "Music" },
  { href: "/app/manage?tab=plugins", tab: "plugins", label: "Plugins", icon: Blocks, group: "Music" },
  { href: "/app/manage?tab=sources", tab: "sources", label: "Sources", icon: Waypoints, group: "Music" },
  { href: "/app/manage?tab=health", tab: "health", label: "Health", icon: HeartPulse, group: "Operations" },
  { href: "/app/manage?tab=jobs", tab: "jobs", label: "Activity", icon: ListChecks, group: "Operations" },
  { href: "/app/manage?tab=workers", tab: "workers", label: "Workers", icon: Cpu, group: "Operations" },
  { href: "/app/manage?tab=analysis", tab: "analysis", label: "Analysis", icon: Waves, group: "Operations" },
  { href: "/app/manage?tab=wrapped", tab: "wrapped", label: "Wrapped", icon: Gift, group: "Operations" },
  { href: "/app/manage?tab=spotify", tab: "spotify", label: "Imports", icon: KeyRound, group: "Operations" },
] as const satisfies readonly AdminPlace[];

/** Every service shares the Imports page. */
const adminTab = (value: string | null) => { const tab = resolveManageTab(value); return value === "dj" ? "plugin:dj" : value?.startsWith("plugin:") ? value : tab === "youtube" ? "spotify" : tab; };

/** Importing needs somebody who finds the songs. */
function useAdminDestinations(): AdminPlace[] {
  const { imports } = useSources(), features = useFeatures();
  return useMemo(() => {
    const own = adminDestinations.filter(({ tab }) => imports || tab !== "spotify"), at = own.findIndex(({ tab }) => tab === "stations") + 1;
    // A page that a plugin draws itself for administrators stands among Mint's own.
    const theirs = features.flatMap((feature) => feature.pages.filter(({ admin, app }) => admin && app).slice(0, 1).map(({ name, icon }): AdminPlace => ({ href: `/app/manage?tab=plugin:${feature.id}`, tab: `plugin:${feature.id}`, label: name, group: "Music",
      icon: ({ className }) => <FeatureGlyph icon={icon} className={className} /> })));
    return [...own.slice(0, at), ...theirs, ...own.slice(at)];
  }, [imports, features]);
}
const adminGroups = ["People", "Music", "Operations"] as const;

/** Brings the open page's link into its own scrolling list, without ever scrolling the window. */
function revealCurrent(list: HTMLElement | null, axis: "x" | "y") {
  const item = list?.querySelector<HTMLElement>('[aria-current="page"]');
  if (!list || !item) return;
  const box = list.getBoundingClientRect(), at = item.getBoundingClientRect(), pad = axis === "y" ? 44 : 16;
  if (axis === "y") {
    if (at.top < box.top + pad) list.scrollTop += at.top - box.top - pad;
    else if (at.bottom > box.bottom - pad) list.scrollTop += at.bottom - box.bottom + pad;
  } else if (at.left < box.left + pad || at.right > box.right - pad) list.scrollLeft += at.left + at.width / 2 - (box.left + box.width / 2);
}

/** Marks which ends of a scrolling list hide more places, so the stylesheet can fade them. */
function useScrollEdges(list: React.RefObject<HTMLElement | null>, axis: "x" | "y", active: boolean) {
  useEffect(() => {
    const element = list.current;
    if (!element || !active) return;
    const mark = () => {
      const start = axis === "x" ? element.scrollLeft : element.scrollTop;
      const room = axis === "x" ? element.scrollWidth - element.clientWidth : element.scrollHeight - element.clientHeight;
      element.dataset.moreStart = start > 2 ? "yes" : "";
      element.dataset.moreEnd = room - start > 2 ? "yes" : "";
    };
    mark();
    element.addEventListener("scroll", mark, { passive: true });
    const sized = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(mark);
    sized?.observe(element);
    return () => { element.removeEventListener("scroll", mark); sized?.disconnect(); };
  }, [list, axis, active]);
}

export function ListeningHeader({ home = false, isAdmin = false, children }: {
  home?: boolean; isAdmin?: boolean; children?: React.ReactNode;
}) {
  const path = (usePathname() ?? "").replace(/\/+$/, "");
  if (home) return path === "/app" ? <header className="listening-home-header"><Logo href="/app" />{children}</header> : null;
  if (!isAdminWorkspace(path, isAdmin)) return null;
  return <div className="listening-topbar flex h-16 shrink-0 items-center justify-between gap-3 px-5 sm:px-10 xl:px-12">
    <span className="md:hidden"><Logo href="/app" /></span>
    <div className="ml-auto flex shrink-0 items-center gap-3">{children}</div>
  </div>;
}

export function ListeningSidebarBrand({ isAdmin = false }: { isAdmin?: boolean }) {
  const path = usePathname();
  return isAdminWorkspace(path, isAdmin)
    ? <div className="flex h-16 shrink-0 items-center justify-center px-2 lg:justify-start lg:px-8"><Logo iconOnly href="/app" /></div>
    : null;
}

export function MobileNav({ isAdmin = false, accountName, pendingRequests = 0, activity, ask }: {
  isAdmin?: boolean; accountName?: string; pendingRequests?: number; activity?: React.ReactNode; ask?: React.ReactNode;
}) {
  const path = usePathname();
  const searchParams = useSearchParams();
  const adminArea = isAdminWorkspace(path, isAdmin);
  const tab = adminTab(searchParams.get("tab"));
  const { words } = useTheme().theme;
  const places = useAdminDestinations(), destinations = useDestinations(), links = adminArea ? places : destinations;
  const strip = useRef<HTMLElement>(null);
  useScrollEdges(strip, "x", adminArea);
  useLayoutEffect(() => { if (adminArea) revealCurrent(strip.current, "x"); }, [adminArea, tab, places.length]);
  return (
    <nav
      ref={strip}
      aria-label={adminArea ? "Admin navigation" : "Main navigation"}
      className={clsx("mobile-navigation flex items-center border-t border-line bg-background px-2 pb-[var(--safe-area-bottom)] md:hidden",
        // The admin portal has more places than a phone is wide, so they scroll and the hidden ends fade.
        adminArea ? "admin-strip overflow-x-auto overscroll-x-contain [scrollbar-width:none]" : "justify-around")}
    >
      {adminArea && <Link href="/app" aria-label="Back to music"
        className="flex min-h-16 min-w-[4.5rem] flex-1 flex-col items-center justify-center gap-1 rounded-xl text-[11px] font-semibold whitespace-nowrap text-muted hover:text-fg">
        <ArrowLeft className="size-5" aria-hidden /><span>Music</span>
      </Link>}
      {links.map((place) => { const { href, label, icon: Icon } = place; return (
        <Link
          key={href}
          href={href}
          data-place={"word" in place ? place.word : undefined}
          aria-current={(adminArea ? places.find((d) => d.href === href)?.tab === tab : isAppDestinationActive(path, href)) ? "page" : undefined}
          className={clsx(
            "flex min-h-16 flex-1 flex-col items-center justify-center gap-1 rounded-xl font-semibold whitespace-nowrap", adminArea ? "text-[11px]" : "text-[10px]", adminArea ? "min-w-[4.5rem]" : "min-w-0",
            (adminArea ? places.find((d) => d.href === href)?.tab === tab : isAppDestinationActive(path, href)) ? "text-fg" : "text-muted hover:text-fg",
          )}
        >
          <Icon className="size-5" aria-hidden />
          <span>{"word" in place && (words as Record<string, string | undefined>)[place.word] || label}</span>
        </Link>
      ); })}
      {!adminArea && accountName && <div className="flex shrink-0 items-center gap-1">
        {activity}{ask}<SettingsLink name={accountName} pendingRequests={pendingRequests} compact />
      </div>}
    </nav>
  );
}

export function SettingsLink({ name, pendingRequests = 0, compact = false }: { name: string; pendingRequests?: number; compact?: boolean }) {
  const path = usePathname(), photo = useMyPhoto();
  return (
    <Link
      href="/app/settings"
      data-place="settings"
      aria-label={pendingRequests > 0 ? `Settings (${pendingRequests} pending in Admin portal)` : "Settings"}
      aria-current={isAppDestinationActive(path, "/app/settings") ? "page" : undefined}
      className="relative flex min-h-11 items-center gap-3 rounded-full px-2 text-sm text-muted hover:text-fg"
    >
      {!compact && <span className="hidden max-w-40 truncate sm:inline">{name}</span>}
      <span className="grid size-10 place-items-center overflow-hidden rounded-full bg-elevated font-bold text-fg">
        {photo ? <img src={pictureUrl(photo)} alt="" className="size-full object-cover" /> : name.slice(0, 1)}</span>
      {pendingRequests > 0 && (
        <span
          aria-hidden
          className="absolute top-0 right-1 grid min-w-5 place-items-center rounded-full bg-warn px-1.5 py-0.5 text-[10px] font-bold text-bg md:hidden"
        >
          {pendingRequests}
        </span>
      )}
    </Link>
  );
}

export function SidebarNav({ isAdmin, pendingRequests, controlledPendingRequests, playlistsAvailable = true, accountName, activity, ask }: Props) {
  const { words, look } = useTheme().theme;
  const path = usePathname();
  const places = useAdminDestinations(), destinations = useDestinations();
  const searchParams = useSearchParams();
  const [livePending, setPending] = useState(pendingRequests);
  const pending = controlledPendingRequests ?? livePending;
  useRealtime((event) => {
    if (controlledPendingRequests === undefined && event.type === "access-request") setPending(event.data.pending);
  });

  const adminArea = isAdminWorkspace(path, isAdmin), tab = adminTab(searchParams.get("tab"));
  const adminList = useRef<HTMLDivElement>(null);
  useScrollEdges(adminList, "y", adminArea);
  useLayoutEffect(() => { if (adminArea) revealCurrent(adminList.current, "y"); }, [adminArea, tab, places.length]);

  if (adminArea) {
    return (
      <nav className="admin-nav flex min-h-0 flex-1 flex-col px-2 lg:px-4" aria-label="Admin navigation">
        <div className="admin-title mb-4 hidden shrink-0 px-4 lg:block">
          <p className="flex items-center gap-2 text-lg font-bold"><ShieldCheck className="size-5 text-muted" aria-hidden />Admin portal</p>
          <p className="mt-1 text-xs text-muted">Keep the listening room running.</p>
        </div>
        {/* Only the places scroll, so they never run under the player and Back to music stays in reach. */}
        <div ref={adminList} className="admin-places -mx-2 min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 [scrollbar-width:thin] lg:-mx-4 lg:px-4">
        {adminGroups.map((group) => (
          <div key={group} className="admin-group mb-4 last:mb-2">
            <p className="mb-2 hidden px-4 text-[10px] font-bold tracking-[0.12em] text-faint uppercase lg:block">{group}</p>
            <ul className="space-y-1">
              {places.filter((place) => place.group === group).map(({ href, tab: value, label, icon: Icon }) => (
                <li key={href}>
                  <Link href={href} title={label} aria-label={value === "requests" && pending > 0 ? `${label} (${pending} pending)` : label} aria-current={tab === value ? "page" : undefined}
                    className={clsx("flex min-h-12 items-center justify-center gap-3 rounded-xl border px-2 text-sm font-semibold lg:justify-start lg:px-4",
                      tab === value ? "border-line/70 bg-elevated text-fg" : "border-transparent text-muted hover:bg-surface hover:text-fg")}>
                    <Icon className="size-5 shrink-0" aria-hidden />
                    <span className="hidden lg:inline">{label}</span>
                    {value === "requests" && pending > 0 && <Badge tone="warning">{pending}</Badge>}
                  </Link>
                </li>
              ))}
            </ul>
          </div>
        ))}
        </div>
        <Link href="/app" aria-label="Back to music" title="Back to music"
          className="admin-back mt-2 mb-4 flex min-h-12 shrink-0 items-center justify-center gap-3 rounded-xl bg-elevated px-2 text-sm font-semibold hover:bg-hover lg:justify-start lg:px-4">
          <ArrowLeft className="size-5 shrink-0" aria-hidden />
          <span className="hidden lg:inline">Back to music</span>
        </Link>
      </nav>
    );
  }

  return (
    <nav className="flex min-h-0 flex-1 flex-col" aria-label="Main navigation">
      <ul className="app-places shrink-0 space-y-1 px-2 pt-3 lg:px-4">
        {destinations.map(({ href, icon: Icon, word, label: name }) => { const label = (words as Record<string, string | undefined>)[word] || name; return (
          <li key={href}>
            <Link
              href={href}
              data-place={word}
              aria-label={label}
              aria-current={isAppDestinationActive(path, href) ? "page" : undefined}
              className={clsx(
                "flex min-h-12 items-center justify-center gap-4 rounded-xl px-2 text-sm font-semibold transition-colors lg:justify-start lg:px-4",
                isAppDestinationActive(path, href) ? "bg-elevated text-fg" : "text-muted hover:bg-surface hover:text-fg",
              )}
            >
              <Icon className="size-5 shrink-0" aria-hidden />
              <span className="place-name hidden lg:inline">{label}</span>
            </Link>
          </li>
        ); })}
        <FeaturePlaces />
        {ask && <li>{ask}</li>}
      </ul>

      <SidebarPlaylists available={playlistsAvailable} />

      <div className="app-account mt-auto shrink-0 space-y-1 p-2 lg:p-4">
        {accountName && <div className="flex flex-col items-center justify-center lg:flex-row lg:justify-start [&>[role=status]:not(:empty)]:mr-2">
          {activity}{look === "desktop95" && <Clock />}<SettingsLink name={accountName} pendingRequests={pending} compact />
          <span className="account-name ml-2 hidden truncate text-sm text-muted lg:block">{accountName}</span>
        </div>}
        <FeaturePlaces account />
        {isAdmin && (
          <Link
            href="/app/manage"
            data-place="admin"
            aria-label={pending > 0 ? `Admin portal (${pending} pending)` : "Admin portal"}
            aria-current={isAppDestinationActive(path, "/app/manage") ? "page" : undefined}
            className={clsx(
              "flex min-h-12 items-center justify-center gap-3 rounded-xl px-2 text-sm font-semibold transition-colors lg:justify-between",
              isAppDestinationActive(path, "/app/manage") ? "bg-elevated text-fg" : "text-muted hover:bg-surface hover:text-fg",
            )}
          >
            <span className="flex items-center gap-4">
              <span className="grid size-10 shrink-0 place-items-center"><ShieldCheck className="size-5" aria-hidden /></span>
              <span className="hidden lg:inline">Admin portal</span>
            </span>
            {pending > 0 && (
              <Badge tone="warning" className="inline-flex lg:mr-2">
                {pending}
              </Badge>
            )}
          </Link>
        )}
      </div>
    </nav>
  );
}
