import { Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { StationPage, StationsHub } from "./stations";
import { later } from "./later";
import { MixPage } from "./mixes";
import { PlayingBar } from "./features/app-bar";
import { useAppServices } from "./features/app-frames";
import { apps } from "./features/apps";
import { inApp, tellApp } from "./features/inside";
import { PlansDone, PlansPage, PublicHome, usePublicHome } from "./public-home";
import { BillingHost, PlanPage } from "./billing";
import { LegalText } from "./legal";
import { askMint, AssistantButton, AssistantHost } from "./assistant";
import { usePlayer } from "@/components/app/player";
import { PageWash } from "@/components/app/page-wash";
import { useTheme } from "@/lib/theme";
import { health } from "./health";
import type { TrackView } from "@mint/core/events";
import { LoginForm } from "./login-form";
import RequestAccessPage from "./request-access";
import { alertJoinRequest } from "./join-alerts";
import { Logo } from "@/components/logo";
import { RealtimeProvider, useRealtime, useRealtimeStatus } from "@/components/realtime";
import { GlobalSearch, type ProviderResult, type ProviderSearchResults } from "@/components/app/global-search";
import { MusicBrowser } from "@/components/app/music-browser";
import { ListeningHeader, ListeningSidebarBrand, MobileNav, PendingRequestsCounter, SettingsLink, SidebarNav } from "@/components/app/sidebar-nav";
import { MusicStage, PlayerProvider, PageShortcuts } from "@/components/app/player";
import { ToastProvider, useToast } from "@/components/ui/toast";
import { collectionIdentity, type PlayerCollection } from "@/lib/player-protocol";
import { browserLogout, browserSession, type BrowserUser } from "./auth-api";
import { retireLegacyOffline } from "./legacy-service-worker";
import Link from "./link";
import { OpenInApp } from "./open-in-app";
import { navigate, safeMemberDestination, usePathname, useSearchParams } from "./navigation";
import { browserRoute, type AdminKind, type BrowserRoute } from "./routes";
import { BrowserCollections, BrowserCollectionDetail } from "./collections";
import { ReportIssueHost } from "@/components/app/report-issue";
import { SongAdminHost, SONGS_REMOVED } from "./song-admin";
import { searchCatalog, searchPlugins, type CatalogKind } from "./catalog-api";
import { bestOfBoth, catalogResult, ofKind, pluginResult, resultSong } from "./find-music";
import { useSources } from "./sources";
import { searchOn, searchStart, type PluginRow, type SearchFrom } from "@mint/client/plugins";
import { withoutTwins } from "@mint/client/plugin-links";
import { BrowserArtistPage, LibraryArtistPage } from "./artist-page";
import { BrowserAlbumPage, BrowserSongPage, LibraryAlbumCompletion, albumPageHref, artistPageHref } from "./catalog-pages";
import { AroundPage, PeopleMatches, PeoplePage, ProfilePage, useFound } from "./profiles";
import { SearchLanding } from "./search-landing";
import { addPick } from "./search-recents";
import { filterKind, findPlaylists, lyricMatches, lyricsSearchPath, songSearch, type LyricMatch, type SearchFilter } from "@mint/client/search";
import { PagesFooter, useNearEnd } from "./infinite-pages";
import { useLive } from "./library-home";
import { lastMusic, musicRequest, type CollectionList } from "@/lib/music-client";
import { ImportStoreProvider, useImportStore } from "./imports";
import { RadioHost } from "./radio-host";
import { SmartShuffleHost } from "./smart-shuffle-host";
import { BrowserHome } from "./home";
import { PeopleHost } from "./people";
import { ImportActivity, SongAddButton, SongPlayButton, SongRow } from "./song-row";
import { BrowserSettings } from "./settings";
import { BrowserWrapped } from "./wrapped";
import { LookScene, WindowBar } from "./look-parts";
import { PlaylistJoinPage } from "./playlist-join";
import { BlendDetailPage, BlendJoinPage } from "./blend-pages";
import { JamProvider } from "./jam-host";
import { BrowserJamJoin } from "./jam-join";
import { FeatureActionsHost } from "./features/actions";
import { noticeToast } from "./features/bell";
import { featuresFor } from "./features/load";
import { recentFor } from "@/lib/recent";
import { featuresLive, tellFeatures } from "@mint/client/features";
import { JamChip } from "@/components/app/jam-button";

type SessionState =
  | { kind: "loading" }
  | { kind: "guest"; notice?: string }
  | { kind: "member"; user: BrowserUser; warning?: string }
  | { kind: "error"; message: string };

const unavailableMessage = "This page is not available in the Rust-served browser yet. Existing server data has not been removed.";
const playerCapabilities = { devices: true, history: true, analysis: true, discovery: false };

const isAdminRoute = (route: BrowserRoute): route is { kind: AdminKind } => route.kind.startsWith("admin-") && route.kind !== "admin-plugin";
const loadAdmin = () => import("./admin-pages"), loadSupport = () => import("./support");
const AdminPage = later(loadAdmin, "AdminPage"), SupportPage = later<"SupportPage", object>(loadSupport, "SupportPage"), SupportArticle = later<"SupportArticle", { slug: string }>(loadSupport, "SupportArticle");
const FeaturePage = later<"FeaturePage", { id: string; page: string; item?: string }>(() => import("./features/page"), "FeaturePage"), FeatureAdminPage = later<"FeatureAdminPage", { id: string }>(() => import("./features/admin"), "FeatureAdminPage");
const PluginInApp = later<"PluginInApp", { route: BrowserRoute }>(() => import("./features/in-app"), "PluginInApp");
const ConnectPage = later(() => import("./connect"), "ConnectPage"), JamVisitor = later(() => import("./jam-visitor"), "JamVisitor");

export function BrowserApp() {
  const pathname = usePathname();
  const params = useSearchParams();
  const [session, setSession] = useState<SessionState>({ kind: "loading" });
  const [cleanup, setCleanup] = useState(0);
  const [sessionGeneration, setSessionGeneration] = useState(0);
  const request = useRef(0);
  const protectedRoute = pathname === "/app" || pathname.startsWith("/app/") || pathname === "/oauth/authorize";
  const member = session.kind === "member" ? session.user : null;
  featuresFor(member?.id);
  recentFor(member?.id);
  const route = browserRoute(pathname, params, member?.role === "admin");

  const refresh = useCallback(async () => {
    const generation = ++request.current;
    try {
      const user = await browserSession();
      if (request.current !== generation) return;
      setSession(user ? { kind: "member", user } : { kind: "guest" });
    } catch {
      if (request.current !== generation) return;
      setSession((current) => current.kind === "member"
        ? { ...current, warning: "Your session could not be refreshed. Check your connection." }
        : { kind: "error", message: "Your session could not be checked. Try again." });
    }
  }, []);

  useEffect(() => {
    let active = true;
    const requestSequence = request;
    queueMicrotask(() => { if (active) void refresh(); });
    const authenticated = (event: Event) => {
      const user = (event as CustomEvent<BrowserUser>).detail;
      request.current++;
      setSessionGeneration((value) => value + 1);
      setSession({ kind: "member", user });
    };
    const expired = () => { void refresh(); };
    const visible = () => { if (document.visibilityState === "visible") void refresh(); };
    const channel = "BroadcastChannel" in window ? new BroadcastChannel("mint-access") : null;
    if (channel) channel.onmessage = (event) => {
      if (event.data?.type !== "sign-out") return;
      request.current++;
      setSession({ kind: "guest", notice: "You signed out in another Mint tab." });
      setCleanup((value) => value + 1);
    };
    const timer = window.setInterval(visible, 60_000);
    window.addEventListener("mint:authenticated", authenticated);
    window.addEventListener("mint:session-expired", expired);
    window.addEventListener("focus", visible);
    return () => {
      active = false;
      requestSequence.current++;
      channel?.close();
      window.clearInterval(timer);
      window.removeEventListener("mint:authenticated", authenticated);
      window.removeEventListener("mint:session-expired", expired);
      window.removeEventListener("focus", visible);
    };
  }, [refresh]);

  // A failure is tried again the next time Mint opens.
  useEffect(() => { void retireLegacyOffline().catch((error: unknown) => console.error("Old offline data could not be removed", error)); }, []);

  useEffect(() => {
    if (!cleanup) return;
    try {
      for (const key of Object.keys(localStorage)) if (key.startsWith("mint:player:")) localStorage.removeItem(key);
    } catch {
      queueMicrotask(() => setSession((current) => current.kind === "guest"
        ? { ...current, notice: "You signed out, but saved device data could not be cleared. Check browser storage settings." } : current));
    }
  }, [cleanup]);

  useEffect(() => {
    // A Jam's invite also works without an account; that page asks to sign in when it has to.
    if (protectedRoute && session.kind === "guest" && route.kind !== "jam") {
      const next = safeMemberDestination(`${pathname}${window.location.search}${window.location.hash}`, window.location.origin);
      navigate(`/login?${new URLSearchParams({ next })}`, true);
    } else if (protectedRoute && session.kind === "member" && route.kind === "redirect") {
      navigate(route.href, true);
    } else if (pathname === "/login" && session.kind === "member") {
      navigate(safeMemberDestination(params.get("next"), window.location.origin), true);
    }
  }, [pathname, params, protectedRoute, route, session.kind]);

  const signOut = async () => {
    await browserLogout();
    request.current++;
    const channel = "BroadcastChannel" in window ? new BroadcastChannel("mint-access") : null;
    channel?.postMessage({ type: "sign-out" });
    channel?.close();
    setSession({ kind: "guest" });
    setCleanup((value) => value + 1);
    navigate("/", true);
  };

  /** Signs out but stays on the page, which then asks who is signing in. */
  const switchAccount = async () => {
    await browserLogout();
    request.current++;
    setSession({ kind: "guest" });
  };

  const guest = session.kind === "guest";
  useEffect(() => { if (guest) tellApp({ signedOut: true }); }, [guest]);
  if (member && inApp()) return <Suspense><PluginInApp key={member.id} route={route} /></Suspense>;

  return <RealtimeProvider key={member ? `${member.id}:${sessionGeneration}` : "guest"} enabled={!!member}>
    {session.kind === "guest" && route.kind === "jam" ? <PublicShell user={null} notice={session.notice}><OpenInApp /><Suspense><JamVisitor key={route.code} code={route.code} /></Suspense></PublicShell>
      : protectedRoute ? session.kind === "loading" || session.kind === "guest"
      ? <CenteredStatus>Checking your account…</CenteredStatus>
      : session.kind === "error" ? <CenteredStatus>
        <p role="alert">{session.message}</p>
        <button type="button" className="mt-4 min-h-11 rounded-full bg-elevated px-5" onClick={() => void refresh()}>Try again</button>
      </CenteredStatus>
      : route.kind === "redirect" ? <CenteredStatus>Opening your page…</CenteredStatus>
      : route.kind === "connect" ? <PublicShell user={member}><Suspense><ConnectPage user={session.user} query={params.toString()} onSwitch={switchAccount} /></Suspense></PublicShell>
      : <MemberShell user={session.user} warning={session.warning} route={route} onSignOut={signOut} />
      : <PublicShell user={member} notice={session.kind === "guest" ? session.notice : undefined}>
        {session.kind === "error" && <div role="alert" className="mx-auto mt-4 max-w-7xl px-5 text-sm text-warn">
          {session.message} <button type="button" className="underline" onClick={() => void refresh()}>Try again</button>
        </div>}
        <Suspense><PublicPage route={route} user={member} /></Suspense>
      </PublicShell>}
  </RealtimeProvider>;
}

function CenteredStatus({ children }: { children: React.ReactNode }) {
  return <main className="mx-auto max-w-xl px-5 py-20 text-muted" role="status">{children}</main>;
}

function PublicShell({ user, notice, children }: { user: BrowserUser | null; notice?: string; children: React.ReactNode }) {
  const home = usePublicHome(), foot = "inline-flex min-h-11 items-center text-muted hover:text-fg";
  return <div className="relative isolate flex min-h-dvh flex-col">
    <PageWash page="home" behind />
    <a href="#public-content" className="skip-link">Skip to content</a>
    <header className="sticky top-0 z-30 bg-bg/30 backdrop-blur-xl">
      <div className="mx-auto flex h-16 max-w-7xl items-center gap-2 px-4 sm:gap-6 sm:px-8">
        <Logo href={user ? "/app" : "/"} />
        <nav aria-label="Public navigation" className="flex items-center gap-1 text-sm font-medium text-muted sm:ml-4 sm:gap-4">
          {home?.selling && <Link href="/plans" className="inline-flex min-h-11 items-center px-2 hover:text-fg">Plans</Link>}
          <Link href="/support" className="inline-flex min-h-11 items-center px-2 hover:text-fg">Help</Link>
        </nav>
        <Link href={user ? "/app" : "/login"} className="ml-auto inline-flex min-h-11 items-center rounded-full px-3 text-sm font-semibold text-muted hover:text-fg">
          {user ? "Open Mint" : "Sign in"}
        </Link>
      </div>
    </header>
    <main id="public-content" tabIndex={-1} className="flex-1 focus:outline-none">
      {notice && <p role="status" className="mx-auto mt-4 max-w-7xl px-5 text-sm text-warn">{notice}</p>}
      {children}
    </main>
    <footer className="border-t border-white/15">
      <div className="mx-auto flex max-w-7xl flex-col gap-2 px-5 py-8 text-sm text-muted sm:flex-row sm:items-center sm:justify-between sm:px-8">
        <p>{home?.business || "Music for the people you like, in Mint."}</p>
        <nav aria-label="More" className="flex flex-wrap gap-x-5">
          <Link href="/support" className={foot}>Help</Link>{home?.selling && <Link href="/plans" className={foot}>Plans</Link>}
          {home?.legal.map(({ kind, title }) => <Link key={kind} href={`/legal/${kind}`} className={foot}>{title}</Link>)}
        </nav>
      </div>
    </footer>
  </div>;
}

function JoinLink() {
  const selling = usePublicHome()?.selling;
  return <Link href={selling ? "/plans" : "/request-access"} className="font-semibold text-fg hover:underline">{selling ? "See the plans" : "Request access"}</Link>;
}

function PublicPage({ route, user }: { route: BrowserRoute; user: BrowserUser | null }) {
  if (route.kind === "login") {
    const next = new URLSearchParams(window.location.search).get("next") ?? undefined;
    return <div className="mx-auto w-full max-w-sm px-5 py-20">
      <OpenInApp className="mb-8 rounded-surface" />
      <h1 className="text-4xl font-bold tracking-tight">Welcome back.</h1>
      <p className="mt-3 text-muted">Sign in to your listening room.</p>
      <div className="mt-10"><LoginForm next={next} /></div>
      <p className="mt-8 text-sm text-muted">No account yet? <JoinLink /></p>
      <p className="mt-4 text-sm text-muted">Forgot your password? <Link href="/support/sign-in" className="font-semibold text-fg hover:underline">Get back in</Link></p>
    </div>;
  }
  if (route.kind === "request-access") return <RequestAccessPage user={user} />;
  if (route.kind === "plans") return <PlansPage user={user} />;
  if (route.kind === "plans-done") return <PlansDone />;
  if (route.kind === "legal") return <LegalText key={route.page} kind={route.page} />;
  if (route.kind === "support") return <SupportPage />;
  if (route.kind === "support-article") return <SupportArticle key={route.slug} slug={route.slug} />;
  if (route.kind === "public-home") return <PublicHome user={user} />;
  if (route.kind === "unavailable") return <div className="mx-auto max-w-7xl px-5 py-16"><Unavailable title={route.title} /></div>;
  return <div className="mx-auto max-w-7xl px-5 py-16"><NotFound /></div>;
}

function MemberShell({ user, warning, route, onSignOut }: {
  user: BrowserUser; warning?: string; route: BrowserRoute; onSignOut: () => Promise<void>;
}) {
  return <ToastProvider><PlayerProvider key={user.id} memberId={user.id} capabilities={playerCapabilities}>
    <ImportStoreProvider key={user.id}>
      <RadioHost />
      <SmartShuffleHost />
      <JamProvider key={user.id} userId={user.id}>
        <MemberShellContent key={`${user.id}:${user.role}`} user={user} warning={warning} route={route} onSignOut={onSignOut} />
      </JamProvider>
    </ImportStoreProvider>
  </PlayerProvider></ToastProvider>;
}

function MemberShellContent({ user, warning, route, onSignOut }: {
  user: BrowserUser; warning?: string; route: BrowserRoute; onSignOut: () => Promise<void>;
}) {
  const [pending, setPending] = useState<{ count: number | null; error: boolean }>({ count: null, error: false });
  const counter = useRef<PendingRequestsCounter | null>(null);
  const { showToast } = useToast();
  const live = useRealtimeStatus() === "live";
  useEffect(() => { if (featuresLive(live)) window.dispatchEvent(new Event("mint:session-expired")); }, [live]);
  useRealtime((event) => {
    if (event?.type === "feature") {
      const news = tellFeatures(event.data);
      // Something was switched on or off: the session says what there is now.
      if (news && "list" in news) window.dispatchEvent(new Event("mint:session-expired"));
      else if (news) noticeToast(news, showToast);
    }
    if (event?.type !== "access-request" || user.role !== "admin") return;
    counter.current?.receive(event.data?.pending);
    if (event.data?.requested) alertJoinRequest(showToast, () => navigate("/app/manage"));
  });
  useEffect(() => {
    const current = new PendingRequestsCounter(user.role === "admin", setPending);
    counter.current = current;
    void current.load();
    return () => { current.dispose(); counter.current = null; };
  }, [user.id, user.role]);
  const pendingCount = user.role === "admin" ? pending.count ?? 0 : 0;

  return <div className="app-shell relative grid h-dvh overflow-clip grid-rows-[minmax(0,1fr)_auto_auto] bg-bg md:grid-cols-[5rem_minmax(0,1fr)] md:grid-rows-[minmax(0,1fr)_auto] lg:grid-cols-[18rem_minmax(0,1fr)] xl:grid-cols-[20rem_minmax(0,1fr)]">
      <a href="#listening-content" className="skip-link">Skip to content</a>
      <PageShortcuts />
      <aside className="app-side hidden min-h-0 flex-col border-r border-line/60 md:flex">
        <ListeningSidebarBrand isAdmin={user.role === "admin"} />
        <SidebarNav isAdmin={user.role === "admin"} pendingRequests={pendingCount} controlledPendingRequests={pendingCount} accountName={user.name} activity={<><JamChip compact /><ImportActivity compact /></>} ask={<AssistantButton wide />} />
      </aside>
      <LookScene />
      <div data-admin={route.kind.startsWith("admin") || undefined} className="app-pane relative flex min-h-0 min-w-0 flex-col overflow-clip bg-surface">
        <WindowBar route={route.kind} plugin={route.kind === "plugin" ? route.id : undefined} />
        {route.kind.startsWith("admin") ? <AdminWash /> : <PlayingWash page={route.kind} />}
        <ListeningHeader isAdmin={user.role === "admin"}>
          <AssistantButton /><JamChip /><ImportActivity /><SettingsLink name={user.name} pendingRequests={pendingCount} />
        </ListeningHeader>
        {warning && <p role="alert" className="px-5 py-2 text-sm text-warn">{warning}</p>}
        {user.role === "admin" && pending.error && <p role="alert" className="px-5 py-2 text-sm text-warn">
          Pending account requests could not be loaded. <button type="button" className="min-h-11 underline"
            onClick={() => void counter.current?.load()}>Try again</button>
        </p>}
        <OpenInApp />
        <MusicStage><HeldPage user={user} route={route} onSignOut={onSignOut} /></MusicStage>
        <AssistantHost />
        <FeatureActionsHost />
        <BillingHost signOut={() => void onSignOut()} />
      </div>
      <PlayingBar /><AppServices />
      <ReportIssueHost />
      <PeopleHost userId={user.id} />
      {user.role === "admin" && <SongAdminHost />}
      <MobileNav isAdmin={user.role === "admin"} accountName={user.name} pendingRequests={pendingCount} activity={<><JamChip compact /><ImportActivity compact /></>} ask={<AssistantButton />} />
    </div>;
}

/** What pages of plugins can ask of Mint, and nothing of them for the next person who signs in. */
function AppServices() {
  useEffect(() => () => apps.clear(), []);
  return useAppServices();
}

/** Admin pages keep out of the music's colours, but a theme that draws its own page (Pocket's screen) still draws it. */
function AdminWash() {
  return useTheme().theme.backdrop === "theme" ? <div aria-hidden className="theme-wash"><i /></div> : null;
}

/** Follows the song, so the page takes its colours from what is playing. */
function PlayingWash({ page }: { page: string }) {
  return <PageWash page={page} playing={usePlayer()?.state.track?.thumb} />;
}

/** The full-screen player is a route, but the page under it stays mounted so opening and dragging the sheet never re-renders it. */
function HeldPage({ user, route, onSignOut }: { user: BrowserUser; route: BrowserRoute; onSignOut: () => Promise<void> }) {
  const [held, setHeld] = useState(route);
  if (route.kind !== "now-playing" && JSON.stringify(route) !== JSON.stringify(held)) setHeld(route);
  const shown = route.kind === "now-playing" ? held : route;
  // A removed song may be anywhere on the page, so the page loads again without it.
  const [round, setRound] = useState(0);
  useEffect(() => {
    const reload = () => setRound((value) => value + 1);
    window.addEventListener(SONGS_REMOVED, reload);
    return () => window.removeEventListener(SONGS_REMOVED, reload);
  }, []);
  useEffect(() => { health.opened(); }, []);
  useEffect(() => { health.screen(shown.kind); }, [shown.kind]);
  // Fetched while nothing else goes on, so the admin portal opens at once.
  useEffect(() => {
    if (user.role !== "admin") return;
    const timer = window.setTimeout(() => void loadAdmin().catch(() => undefined), 8000);
    return () => window.clearTimeout(timer);
  }, [user.role]);
  return <Suspense><MemberPage key={round} user={user} route={shown} onSignOut={onSignOut} /></Suspense>;
}

function MemberPage({ user, route, onSignOut }: { user: BrowserUser; route: BrowserRoute; onSignOut: () => Promise<void> }) {
  if (route.kind === "home") return <MemberHome />;
  if (route.kind === "plugin") return <FeaturePage id={route.id} page={route.page} item={route.item} />;
  if (route.kind === "admin-plugin") return user.role === "admin" ? <FeatureAdminPage id={route.id} /> : <NotFound />;
  if (route.kind === "search") return <MemberSearch key={user.id} />;
  if (route.kind === "library" && route.collection?.kind === "artist") return <LibraryArtistPage key={route.collection.id} id={route.collection.id} />;
  if (route.kind === "library") return <MusicBrowser initialCollection={route.collection} catalogExtrasAvailable={false}
    footer={route.collection && <LibraryCatalogLinks key={JSON.stringify(route.collection)} collection={route.collection} />} />;
  if (route.kind === "artist") return <BrowserArtistPage key={route.id} id={route.id} />;
  if (route.kind === "song") return <BrowserSongPage key={route.id} id={route.id} />;
  if (route.kind === "people") return <PeoplePage />;
  if (route.kind === "member") return route.around ? <AroundPage key={`${route.id}/${route.around}`} id={route.id} around={route.around} /> : <ProfilePage key={route.id} id={route.id} />;
  if (route.kind === "album") return <BrowserAlbumPage key={route.id} id={route.id} />;
  if (route.kind === "blend-join") return <BlendJoinPage key={route.code} code={route.code} />;
  if (route.kind === "playlist-join") return <PlaylistJoinPage key={route.code} code={route.code} />;
  if (route.kind === "blend") return <BlendDetailPage key={route.id} id={route.id} selfId={user.id} />;
  if (route.kind === "jam") return <BrowserJamJoin key={route.code} code={route.code} />;
  if (route.kind === "stations") return <StationsHub />;
  if (route.kind === "mix") return <MixPage key={route.id} id={route.id} />;
  if (route.kind === "station") return <StationPage key={route.id} id={route.id} />;
  if (route.kind === "collections") return <BrowserCollections tab={route.tab} />;
  if (route.kind === "collection") return <BrowserCollectionDetail key={route.id} id={route.id} />;
  if (route.kind === "wrapped") return <BrowserWrapped />;
  if (route.kind === "plan") return <PlanPage />;
  if (isAdminRoute(route)) return <AdminPage kind={route.kind} user={user} />;
  if (route.kind === "now-playing") return null;
  if (route.kind === "settings") return <BrowserSettings user={user} onSignOut={onSignOut} />;
  if (route.kind === "unavailable") {
    if (route.title === "Admin portal" && user.role !== "admin") return <Unavailable title="Admin portal" message="An administrator account is required for this page." />;
    return <Unavailable title={route.title} />;
  }
  return <NotFound />;
}

/** The whole list behind one filter, as far as it was scrolled. */
type MoreResults = { key: string; rows: ProviderResult[]; next?: SearchFrom; loading: boolean; failed: boolean; silent: string[] };

function MemberSearch() {
  const [query, setQuery] = useState(() => new URLSearchParams(window.location.search).get("q")?.slice(0, 100) ?? "");
  const [results, setResults] = useState<ProviderSearchResults | null>(null);
  const [retry, setRetry] = useState(0);
  const [filter, setFilter] = useState<SearchFilter>("All");
  const [more, setMore] = useState<MoreResults | null>(null);
  const [lyrics, setLyrics] = useState<{ query: string; matches: LyricMatch[] }>({ query: "", matches: [] });
  const sources = useSources();
  const { data: library, error: libraryError, retry: retryLibrary } = useLive(() => musicRequest<CollectionList>("collections"), () => lastMusic("collections"));
  const store = useImportStore();
  const sourceGeneration = useRef(0);
  const selection = useRef<{ query: string; results: ProviderSearchResults | null }>({ query: query.trim(), results: null });
  const normalized = query.trim();
  const changeQuery = useCallback((value: string) => {
    if (selection.current.query !== value.trim()) {
      sourceGeneration.current++;
      selection.current = { query: value.trim(), results: null };
      setResults(null);
    }
    setQuery(value);
  }, []);
  useEffect(() => {
    if (normalized.length < 2) return;
    const generation = sourceGeneration.current;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      let next: ProviderSearchResults = { query: normalized, artists: [], songs: [], albums: [], playlists: [], error: "", pending: true };
      let known: Pick<ProviderSearchResults, "artists" | "songs"> & { albums: ProviderResult[] } = { artists: [], songs: [], albums: [] }, own: PluginRow[] = [];
      // Each section shows as soon as it is there.
      const show = (part: Partial<ProviderSearchResults>) => {
        if (controller.signal.aborted || generation !== sourceGeneration.current || selection.current.query !== normalized) return;
        next = { ...next, songs: bestOfBoth(known.songs, ofKind(own, "song")), artists: bestOfBoth(known.artists, ofKind(own, "artist"), 20),
          albums: bestOfBoth(known.albums, ofKind(own, "album"), 20), playlists: ofKind(own, "playlist"), ...part };
        selection.current.results = next;
        setResults(next);
      };
      const failed = () => show({ error: "unavailable" });
      void Promise.all([
        ...(sources.catalog ? [
          searchCatalog(normalized, "ytmusic", "song", "us", controller.signal)
            .then((page) => { known = { ...known, songs: page.results.map(catalogResult) }; show(page.corrected ? { corrected: page.corrected } : {}); }, failed),
          searchCatalog(normalized, "ytmusic", "mixed", "us", controller.signal).then((page) => {
            const named = (kind: string) => page.results.filter((item) => item.kind === kind).map(catalogResult);
            known = { ...known, artists: named("artist"), albums: named("album") };
            show(page.corrected ? { corrected: page.corrected } : {});
          }, failed),
        ] : []),
        ...(sources.plugins.some(({ search }) => search.length) ? [
          searchPlugins(normalized, "all", controller.signal).then((page) => { own = page.results; show({ silent: page.failed }); }, failed),
        ] : []),
      ]).then(() => show({ pending: false }));
    }, 350);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [normalized, retry, sources]);
  // The first lookups name only the best matches; a filter goes on through the whole list.
  const kind = filterKind[filter], start = useMemo(() => kind ? searchStart(sources, kind) : {}, [kind, sources]);
  const listKey = kind && normalized.length >= 2 && Object.keys(start).length ? `${kind}:${normalized}` : "";
  const list = more?.key === listKey ? more : null, next = list?.next;
  const lookup = useRef<{ key: string; signal?: AbortSignal; busy: boolean }>({ key: "", busy: false });
  const loadMore = useCallback(async () => {
    const mine = lookup.current;
    if (!kind || mine.key !== listKey || mine.busy) return;
    mine.busy = true;
    const show = (change: (rows: ProviderResult[]) => Partial<MoreResults>) => {
      if (lookup.current === mine) setMore((old) => { const rows = old?.key === listKey ? old.rows : []; return { key: listKey, rows, next, loading: false, failed: false, silent: [], ...change(rows) }; });
    };
    if (next) show(() => ({ loading: true }));
    const page = await searchOn(next ?? start, (at) => searchCatalog(normalized, "ytmusic", kind as CatalogKind, "us", mine.signal, fetch, at), (at) => searchPlugins(normalized, kind, mine.signal, at));
    mine.busy = false;
    show((rows) => {
      const one = withoutTwins([...rows, ...page.catalog.map(catalogResult)], ofKind(page.plugins, kind), ({ id }) => id);
      return { rows: [...one.catalog, ...one.plugins], next: page.next, failed: page.failed, silent: page.silent };
    });
  }, [kind, listKey, normalized, next, start]);
  const first = useRef(loadMore);
  useEffect(() => { first.current = loadMore; });
  useEffect(() => {
    if (!listKey) return;
    const controller = new AbortController();
    lookup.current = { key: listKey, signal: controller.signal, busy: false };
    setMore(null);
    const timer = window.setTimeout(() => void first.current(), 350);
    return () => { window.clearTimeout(timer); controller.abort(); lookup.current = { key: "", busy: false }; };
  }, [listKey, retry, start]);
  const sentinel = useNearEnd(!!next && !list?.failed, loadMore, list);
  useEffect(() => {
    const path = lyricsSearchPath(normalized);
    if (!path) return;
    const controller = new AbortController();
    // An extra: without it, or on an older server, the other results still show.
    const timer = window.setTimeout(() => void fetch(path, { cache: "no-store", signal: controller.signal })
      .then(async (response) => response.ok ? lyricMatches(await response.json()) : [], () => [])
      .then((matches) => { if (!controller.signal.aborted) setLyrics({ query: normalized, matches }); }, () => undefined), 350);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [normalized]);
  const found = useFound(normalized);
  const playlists = useMemo(() => [...findPlaylists(library?.collections ?? [], normalized), ...(found.found?.playlists ?? [])], [library, normalized, found.found]);
  const playlistsFailed = filter === "Playlists" && !library && !!libraryError;
  const shown = useMemo(() => {
    if (!results) return results;
    if (playlistsFailed) return { ...results, error: "unavailable" };
    if (!kind || !listKey) return results;
    if (!list) return { ...results, pending: true };
    const key = `${kind}s` as const;
    const ids = new Set<string>();
    const rows = [...results[key] ?? [], ...list.rows].filter((item) => !ids.has(item.id) && ids.add(item.id));
    return { ...results, [key]: rows, silent: [...new Set([...results.silent ?? [], ...list.silent])], error: results.error || (list.failed && !list.rows.length ? "unavailable" : "") };
  }, [results, list, kind, listKey, playlistsFailed]);
  const songs = useMemo(() => new Map((shown?.songs ?? []).map((song) => [song, resultSong(song)])), [shown]);
  useEffect(() => { store?.seed([...songs.values()]); }, [store, songs]);
  // The server checks a song against the first results of its search; one found further down gets a search of its own.
  const contextOf = (song: ProviderResult) => ({ query: results?.songs.some((known) => known.id === song.id) ? results.query : songSearch(song.title, song.artist) });
  return <>
    <GlobalSearch initialQuery={query} discoverySeeds={[]} discoveryAvailable={false} catalogSearchAvailable={false}
      onQueryChange={changeQuery} onFilterChange={setFilter} providerResults={shown}
      playlists={playlists} lyrics={lyrics.query === normalized ? lyrics.matches : undefined} onPick={addPick}
      footer={!!list?.rows.length && <PagesFooter more={!!next} loading={list.loading} error={list.failed ? "More results couldn’t load." : ""} retry={() => void loadMore()} sentinel={sentinel} />}
      people={(filter === "All" || filter === "People") && <PeopleMatches search={found} only={filter === "People"} />}
      emptyState={() => <SearchLanding />}
      onOpenProviderArtist={(artist) => {
        const href = artistPageHref(artist.id);
        addPick({ id: artist.id, kind: "artist", title: artist.title, subtitle: "", thumb: artist.thumbnail_url ?? null, href });
        navigate(href);
      }}
      onOpenProviderAlbum={(album, kind: "album" | "playlist" = "album") => {
        const href = albumPageHref(album.id);
        addPick({ id: album.id, kind, title: album.title, subtitle: album.artist, thumb: album.thumbnail_url ?? null, href });
        navigate(href);
      }}
      renderProviderSong={(song, variant) => {
        const row = songs.get(song);
        if (!row) return null;
        const context = contextOf(song);
        const onPlay = () => addPick({ id: song.id, kind: "song", title: song.title, subtitle: song.artist, thumb: song.thumbnail_url ?? null });
        return variant === "top" ? <div className="flex items-center gap-2">
          <SongPlayButton songs={[row]} index={0} context={context} onPlay={onPlay} />
          <SongAddButton song={row} context={context} />
        </div> : <SongRow key={`ytmusic:${song.id}`} songs={[row]} index={0} context={context} showAlbum onPlay={onPlay} />;
      }}
      onRetryProvider={() => {
        sourceGeneration.current++;
        selection.current.results = null;
        setResults(null);
        setRetry((value) => value + 1);
        if (libraryError) retryLibrary();
      }} />
  </>;
}

/** Catalog links on library album pages; nothing renders when Mint can't match them confidently. */
function LibraryCatalogLinks({ collection }: { collection: PlayerCollection }) {
  const identity = collection.kind === "album" ? collectionIdentity(collection.id) : null;
  if (!identity) return null;
  return identity.album ? <LibraryAlbumCompletion artist={identity.artist} album={identity.album} /> : null;
}

function MemberHome() {
  return <BrowserHome />;
}

function Unavailable({ title, message = unavailableMessage }: { title: string; message?: string }) {
  return <section><h1 className="text-3xl font-bold tracking-tight sm:text-4xl">{title}</h1>
    <p role="status" className="mt-4 max-w-prose text-sm leading-relaxed text-muted">{message}</p>
    <div className="mt-5 flex flex-wrap gap-3">
      <Link href="/app/library" className="inline-flex min-h-11 items-center rounded-full bg-mint px-5 text-sm font-bold text-mint-ink">Browse music</Link>
      <Link href="/app/search" className="inline-flex min-h-11 items-center rounded-full border border-line px-5 text-sm font-semibold">Search</Link>
    </div>
  </section>;
}

function NotFound() {
  return <section><h1 className="text-3xl font-bold">Page not found</h1>
    <p className="mt-3 text-muted">Check the address or return to Mint.</p>
    <Link href="/" className="mt-4 inline-flex min-h-11 items-center text-mint underline">Go to Mint</Link>
  </section>;
}
