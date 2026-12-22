import { pictureUrl } from "@mint/client/picture";
import { PlanCard } from "./billing";
import { WrappedBanner } from "./wrapped";
import clsx from "clsx";
import { Check, Heart, Play, Search } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { importInvite } from "@mint/client";
import { LIKED_COLORS, STARTER_TEXT, emptyHome, homeLead, homeMood, starterPicks, toggleStarter } from "@mint/client/home";
import { homeStations, stationKind, stationLine } from "@mint/client/stations";
import { useHosting } from "@/components/app/host/host-provider";
import { HostLogo } from "@/components/app/host/host-ui";
import { FeatureCard } from "@/components/app/feature-card";
import { rememberListening } from "@/components/app/page-wash";
import { MintCover } from "@/components/app/mint-cover";
import { ArtistCard, Card, PlayFab, Shelf, ShelfSkeleton, TileArt } from "@/components/app/shelf";
import { useActionMenu } from "@/components/app/action-menu";
import { usePlayer } from "@/components/app/player";
import { useTheme } from "@/lib/theme";
import { useToast } from "@/components/ui/toast";
import { ListeningHeader } from "@/components/app/sidebar-nav";
import { musicRequest } from "@/lib/music-client";
import { recall, rememberLater } from "@/lib/recent";
import type { PlayerCollection, PlayerItem } from "@/lib/player-protocol";
import { AlsoMark, ExplicitMark } from "@/components/ui/primitives";
import { FeatureBell } from "./features/bell";
import { FeatureHomeCards, leadRowClass } from "./features/home";
import { MixCards } from "./mixes";
import { loadAlbum } from "./catalog-api";
import { ytAlbumSongs } from "./catalog-pages";
import { useCatalogArtistMenu } from "./catalog-artist-menu";
import { StationShelf, useStations } from "./stations";
import { stationHref } from "./stations-api";
import { loadHome, loadStarters, shelfHref, type HomeData, type HomeShelf, type HomeSong, type HomeTile } from "./home-api";
import { PluginHint } from "./plugin-hint";
import { useSources } from "./sources";
import { searchesBeyond } from "@mint/client/plugins";
import { useImports, useImportStore } from "./imports";
import Link from "./link";
import { navigate } from "./navigation";
import { Invites, ListeningNow } from "./people";
import { SongRow, type SongRowSong } from "./song-row";
import { spotifyImportClient } from "@/lib/spotify-import-client";

/** The library collection a tile plays, or null when it's a catalog album/artist. */
export function tileCollection(tile: Pick<HomeTile, "kind" | "id">): PlayerCollection | null {
  if (tile.kind === "liked") return { kind: "native-liked", id: "" };
  if (tile.kind === "album" || tile.kind === "artist" || tile.kind === "playlist") return { kind: tile.kind, id: tile.id };
  return null;
}

/** Library albums and artists get the shared player menu (queue, radio, go to); other tiles get Play/Open. */
function tileItem(tile: HomeTile): PlayerItem | null {
  if (tile.kind !== "album" && tile.kind !== "artist") return null;
  return { id: tile.id, type: tile.kind, title: tile.title, ...(tile.imageUrl ? { thumb: tile.imageUrl } : {}) };
}

type Starting = { key: string; phase: "collection" | "loading" | "album"; videoIds: string[] };

/** Starts playback of a tile: library collections play directly; catalog albums add their songs and play track 1 when ready. */
function useTilePlayback() {
  const player = usePlayer();
  const store = useImportStore();
  const { pendingPlay } = useImports();
  const { showToast } = useToast();
  const [starting, setStarting] = useState<Starting | null>(null);
  const request = useRef(0);
  const play = useCallback((tile: HomeTile) => {
    if (!player?.ready) return;
    const key = `${tile.kind}:${tile.id}`;
    const generation = ++request.current;
    const collection = tileCollection(tile);
    if (collection) {
      setStarting({ key, phase: "collection", videoIds: [] });
      void player.command({ action: "collection", collection, shuffle: false });
      return;
    }
    if (tile.kind !== "ytAlbum" || !store) return;
    setStarting({ key, phase: "loading", videoIds: [] });
    void loadAlbum(tile.id).then((album) => {
      if (generation !== request.current) return;
      const songs = ytAlbumSongs(album);
      store.seed(songs);
      store.playAlbum(album.browse_id, songs);
      setStarting({ key, phase: "album", videoIds: songs.flatMap((song) => song.videoId ? [song.videoId] : []) });
    }).catch(() => {
      if (generation !== request.current) return;
      setStarting(null);
      showToast(`Couldn’t play “${tile.title}”. Try again.`, "error");
    });
  }, [player, store, showToast]);
  const pending = (tile: HomeTile) => {
    if (starting?.key !== `${tile.kind}:${tile.id}`) return false;
    if (starting.phase === "collection") return !!player?.busy;
    return starting.phase === "loading" || (!!pendingPlay && starting.videoIds.includes(pendingPlay));
  };
  const playable = (tile: HomeTile) => tile.kind !== "ytArtist" && (tile.kind !== "ytAlbum" || !!store);
  return { play, pending, playable, ready: !!player?.ready };
}

type TilePlayback = ReturnType<typeof useTilePlayback>;

function QuickPick({ tile, playback }: { tile: HomeTile; playback: TilePlayback }) {
  const actions = useActionMenu(tile.title, () => [
    ...(playback.playable(tile) ? [{ label: "Play", onSelect: () => playback.play(tile), disabled: !playback.ready }] : []),
    { label: "Open", onSelect: () => navigate(tile.href) },
  ]);
  return <li {...actions.targetProps} className="group relative min-w-0">
    {actions.menu}
    <Link href={tile.href} className="quick-pick relative isolate flex h-14 items-center gap-3 overflow-hidden rounded-xl bg-elevated pr-3 transition-colors hover:bg-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint motion-reduce:transition-none sm:h-16 sm:pr-14 [@media(hover:none)]:pr-3">
      {/* Each tile is tinted by its own cover. */}
      {tile.imageUrl && <img src={pictureUrl(tile.imageUrl)} alt="" aria-hidden referrerPolicy="no-referrer" className="pick-tint absolute inset-0 -z-10 size-full scale-150 object-cover opacity-45 blur-2xl transition-opacity group-hover:opacity-70" />}
      <TileArt imageUrl={tile.imageUrl} artworkUrls={tile.artworkUrls} liked={tile.kind === "liked"} eager className="h-full w-auto rounded-none shadow-floating" />
      <span className="line-clamp-2 min-w-0 text-sm font-bold leading-tight">{tile.title}</span>
    </Link>
    {/* Like Spotify, compact touch tiles just open; the play button needs room and a pointer that can hover. */}
    {playback.playable(tile) && <span className="absolute right-3 top-1/2 hidden -translate-y-1/2 sm:block [@media(hover:none)]:hidden">
      <PlayFab size="sm" label={tile.title} pending={playback.pending(tile)} disabled={!playback.ready} onPlay={() => playback.play(tile)} />
    </span>}
  </li>;
}

const playableStages = new Set(["ready", "analyzing"]);

function songRowSong(song: HomeSong): SongRowSong {
  return { videoId: song.videoId, title: song.title, importable: song.importable, library: song.library,
    artist: song.artist || null, album: song.album, thumbnail_url: song.imageUrl, explicit: song.explicit, origin: song.origin, also: song.also };
}

/** Library songs Home can't route through the import store (no video ID): they play from the library directly. */
function LibrarySongRow({ song, items, index }: { song: HomeSong; items: PlayerItem[]; index: number }) {
  const player = usePlayer();
  const current = !!song.trackId && player?.state.track?.id === song.trackId;
  const disabled = !player?.ready || index < 0;
  const play = () => { if (!disabled) void player?.command({ action: "items", items, index }); };
  return <li onClick={(event) => { if (!(event.target as Element).closest("button,a")) play(); }}
    className={clsx("group flex min-h-14 items-center gap-3 rounded-control px-2 py-1.5 focus-within:bg-hover", disabled ? "opacity-50" : "cursor-pointer hover:bg-hover")}>
    <button type="button" onClick={play} disabled={disabled} aria-label={`Play ${song.title}`}
      className="relative grid size-12 shrink-0 place-items-center overflow-hidden rounded focus-visible:outline-2 focus-visible:outline-mint disabled:cursor-not-allowed">
      <TileArt imageUrl={song.imageUrl} className="size-12 rounded" />
      <span className="absolute inset-0 grid place-items-center bg-bg/50 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 motion-reduce:transition-none">
        <Play className="size-4 fill-current text-fg" aria-hidden /></span>
    </button>
    <div className="min-w-0 flex-1">
      <p className={clsx("truncate font-semibold", current && "text-mint")}>{song.title}</p>
      {(song.artist || song.explicit || song.also?.length) && <p className="truncate text-sm text-muted">{song.explicit && <ExplicitMark />}<AlsoMark also={song.also} />{song.artist}</p>}
    </div>
  </li>;
}

function SongsShelf({ shelf }: { shelf: Extract<HomeShelf, { kind: "songs" }> }) {
  const store = useImportStore();
  const catalog = useMemo(() => shelf.items.filter((song) => song.videoId), [shelf.items]);
  const songs = useMemo(() => catalog.map(songRowSong), [catalog]);
  const library = useMemo(() => shelf.items.filter((song) => !song.videoId && song.trackId &&
    (!song.library || playableStages.has(song.library.stage))), [shelf.items]);
  const items = useMemo(() => library.map((song): PlayerItem => ({ id: song.trackId!, type: "track", title: song.title,
    ...(song.artist ? { artist: song.artist } : {}), ...(song.album ? { album: song.album } : {}), ...(song.imageUrl ? { thumb: song.imageUrl } : {}), explicit: song.explicit })), [library]);
  useEffect(() => { if (songs.length) store?.seed(songs); }, [store, songs]);
  return <Shelf id={shelf.id} title={shelf.title} subtitle={shelf.subtitle} href={shelfHref(shelf.id)} layout="rows">
    {shelf.items.map((song, index) => {
      const key = `${song.videoId ?? song.trackId ?? "song"}:${index}`;
      if (song.videoId) return <SongRow key={key} songs={songs} index={catalog.indexOf(song)} context={song.context} />;
      return <LibrarySongRow key={key} song={song} items={items} index={library.indexOf(song)} />;
    })}
  </Shelf>;
}

function TileShelf({ shelf, playback }: { shelf: Extract<HomeShelf, { kind: "cards" | "artists" }>; playback: TilePlayback }) {
  const catalogArtistMenu = useCatalogArtistMenu();
  return <Shelf id={shelf.id} title={shelf.title} subtitle={shelf.subtitle} href={shelfHref(shelf.id)}>
    {shelf.items.map((tile, index) => {
      const play = playback.playable(tile) ? { onPlay: () => playback.play(tile), pending: playback.pending(tile), disabled: !playback.ready } : {};
      const round = shelf.kind === "artists" || tile.kind === "artist" || tile.kind === "ytArtist";
      const item = tileItem(tile);
      return round
        ? <ArtistCard key={`${tile.kind}:${tile.id}:${index}`} href={tile.href} title={tile.title} subtitle={tile.subtitle} imageUrl={tile.imageUrl} item={item} menu={tile.kind === "ytArtist" ? catalogArtistMenu({ id: tile.id, name: tile.title, thumbnailUrl: tile.imageUrl }) : undefined} {...play} />
        : <Card key={`${tile.kind}:${tile.id}:${index}`} href={tile.href} title={tile.title} subtitle={tile.subtitle} imageUrl={tile.imageUrl} artworkUrls={tile.artworkUrls}
          liked={tile.kind === "liked"} item={item} {...play} />;
    })}
  </Shelf>;
}

/** Whoever hosts the music, the latest listen, Liked Songs and the first chart or station. */
function Features({ lead, playback }: { lead: ReturnType<typeof homeLead<HomeTile>>; playback: TilePlayback }) {
  const hosting = useHosting(), card = hosting?.host.card;
  const station = homeStations(useStations() ?? [])[0];
  const play = (tile: HomeTile) => playback.playable(tile) ? { onPlay: () => playback.play(tile), pending: playback.pending(tile), disabled: !playback.ready } : undefined;
  const { liked, recent } = lead;
  return <ul aria-label="Start listening" className={leadRowClass}>
    {card && <FeatureCard {...card} colors={hosting.host.colors} onOpen={hosting.openHost} art={<HostLogo className="size-full" ring="#ffffffe6" />} />}
    {recent && <FeatureCard kicker="Recently played" title={recent.title} text={recent.subtitle} tint={recent.imageUrl} href={recent.href} play={play(recent)}
      art={<TileArt imageUrl={recent.imageUrl} artworkUrls={recent.artworkUrls} eager className="w-full rounded-xl shadow-floating" />} />}
    {liked && <FeatureCard kicker="Your favorites" title="Liked Songs" text={liked.subtitle} colors={LIKED_COLORS} href={liked.href} play={play(liked)} art={<Heart className="size-full fill-white/90 text-transparent" />} />}
    <FeatureHomeCards />
    {station && <FeatureCard kicker={stationKind(station)} title={station.title} text={stationLine(station)} colors={[station.cover.accent, station.cover.paper]} href={stationHref(station.id)}
      art={<MintCover cover={station.cover} className="rounded-xl shadow-floating" />} />}
  </ul>;
}

/** Any shelves the server puts together. */
function Shelves({ shelves }: { shelves: HomeShelf[] }) {
  const playback = useTilePlayback();
  return shelves.map((shelf) => shelf.kind === "songs" ? <SongsShelf key={shelf.id} shelf={shelf} /> : <TileShelf key={shelf.id} shelf={shelf} playback={playback} />);
}

/** Large cards, quick picks and shelves, as rendered once Home has loaded. */
export function HomeContent({ data }: { data: HomeData }) {
  const playback = useTilePlayback();
  const lead = homeLead(data.quickPicks);
  return <>
    <Features lead={lead} playback={playback} />
    {lead.picks.length > 0 && <section aria-labelledby="home-quick-picks" className="mt-5">
      <h2 id="home-quick-picks" className="sr-only">Quick picks</h2>
      <ul className="grid grid-cols-2 gap-2 sm:gap-3 lg:grid-cols-3">
        {lead.picks.map((tile) => <QuickPick key={`${tile.kind}:${tile.id}`} tile={tile} playback={playback} />)}
      </ul>
    </section>}
    <MixCards mixes={data.mixes} />
    {/* Your own music first, then stations, then the rest. */}
    <Shelves shelves={data.shelves.slice(0, 2)} />
    <StationShelf />
    <Shelves shelves={data.shelves.slice(2)} />
  </>;
}

export function HomeSkeleton() {
  return <div aria-busy="true">
    <p role="status" className="sr-only">Loading your music…</p>
    <div className="flex gap-3 overflow-hidden sm:gap-4" aria-hidden="true">{[0, 1, 2, 3].map((index) => <div key={index} className="h-48 w-[min(82vw,21rem)] shrink-0 animate-pulse rounded-3xl bg-elevated/60 motion-reduce:animate-none @4xl:w-auto @4xl:flex-1" />)}</div>
    <ul className="mt-5 grid grid-cols-2 gap-2 sm:gap-3 lg:grid-cols-3" aria-hidden="true">
      {Array.from({ length: 6 }, (_, index) => <li key={index} className="flex h-14 items-center gap-3 overflow-hidden rounded-xl bg-elevated/60 sm:h-16">
        <div className="aspect-square h-full animate-pulse bg-elevated motion-reduce:animate-none" />
        <div className="h-4 w-1/2 rounded bg-elevated" />
      </li>)}
    </ul>
    <ShelfSkeleton />
    <ShelfSkeleton round />
  </div>;
}

/** Home before there is anything to show: pictures of artists to pick from, or the search box without them. */
export function HomeStart({ loader = loadStarters }: { loader?: typeof loadStarters }) {
  const { showToast } = useToast();
  const { catalog } = useSources();
  const [artists, setArtists] = useState<HomeTile[] | null>(null);
  useEffect(() => {
    let active = true;
    void (catalog ? loader() : Promise.resolve([])).catch(() => []).then((found) => { if (active) setArtists(found); });
    return () => { active = false; };
  }, [loader, catalog]);
  const [picked, setPicked] = useState<string[]>([]);
  const [step, setStep] = useState<"pick" | "saving" | "saved" | "skipped">("pick");
  if (step === "saved" || step === "skipped" || artists && !artists.length) return <HomeEmpty saved={step === "saved"} />;
  if (!artists) return <ShelfSkeleton round />;
  const save = () => {
    setStep("saving");
    // Home loads again by itself once this is saved.
    void musicRequest("starters", "PUT", starterPicks(artists, picked)).then(() => setStep("saved"),
      () => { setStep("pick"); showToast("Your artists weren’t saved. Try again."); });
  };
  return <StarterArtists artists={artists} picked={picked} saving={step === "saving"}
    onToggle={(id) => setPicked((now) => toggleStarter(now, id))} onSave={save} onSkip={() => setStep("skipped")} />;
}

export function StarterArtists({ artists, picked, saving, onToggle, onSave, onSkip }: {
  artists: HomeTile[]; picked: readonly string[]; saving: boolean; onToggle: (id: string) => void; onSave: () => void; onSkip: () => void;
}) {
  return <section aria-labelledby="home-start" className="mt-4">
    <h2 id="home-start" className="text-2xl font-bold">{STARTER_TEXT.title}</h2>
    <p className="mt-2 text-sm leading-relaxed text-muted">{STARTER_TEXT.text}</p>
    <ul className="mt-5 grid grid-cols-3 gap-x-3 gap-y-5 sm:grid-cols-[repeat(auto-fill,minmax(8.5rem,1fr))] sm:gap-x-5">
      {artists.map((artist) => {
        const on = picked.includes(artist.id);
        return <li key={artist.id}>
          <button type="button" aria-pressed={on} disabled={saving} onClick={() => onToggle(artist.id)}
            className="group w-full rounded-xl text-center focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-mint">
            <span className={clsx("relative block rounded-full transition-transform duration-200 group-hover:scale-[1.03] motion-reduce:transition-none", on && "ring-4 ring-mint")}>
              <TileArt imageUrl={artist.imageUrl ?? null} round className="w-full shadow-floating" />
              {on && <span className="absolute bottom-1 right-1 grid size-8 place-items-center rounded-full bg-mint text-mint-ink"><Check className="size-5" strokeWidth={3} aria-hidden /></span>}
            </span>
            <span className="mt-2 block truncate text-sm font-semibold">{artist.title}</span>
          </button>
        </li>;
      })}
    </ul>
    <div className="sticky bottom-4 mt-6 flex gap-2">
      <button type="button" onClick={onSave} disabled={saving || !picked.length}
        className="min-h-11 rounded-full bg-mint px-6 text-sm font-bold text-mint-ink shadow-floating hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:bg-elevated disabled:text-muted">
        {saving ? "Saving…" : "Done"}</button>
      <button type="button" onClick={onSkip} disabled={saving}
        className="min-h-11 rounded-full bg-elevated px-5 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">Skip</button>
    </div>
    <BringMusic />
  </section>;
}

/** Offers to bring music over from another service, where the server can. */
function BringMusic() {
  const [invite, setInvite] = useState<string | null>(null);
  const { imports } = useSources();
  useEffect(() => {
    if (!imports) return;
    const controller = new AbortController();
    void spotifyImportClient.overview(controller.signal).then((overview) => setInvite(importInvite(overview)), () => undefined);
    return () => controller.abort();
  }, [imports]);
  return imports && invite && <Link href="/app/settings?section=services" className="mt-3 inline-flex min-h-11 items-center rounded-full bg-elevated px-5 text-sm font-bold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">{invite}</Link>;
}

export function HomeEmpty({ saved = false }: { saved?: boolean }) {
  const [query, setQuery] = useState("");
  const beyond = searchesBeyond(useSources()), { title, text } = emptyHome(beyond);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const value = query.trim().slice(0, 100);
    navigate(value ? `/app/search?q=${encodeURIComponent(value)}` : "/app/search");
  };
  return <section aria-labelledby="home-start" className="mt-4 max-w-xl rounded-surface bg-surface p-6 sm:p-8">
    <h2 id="home-start" className="text-2xl font-bold">{saved ? STARTER_TEXT.saved : title}</h2>
    <p className="mt-2 text-sm leading-relaxed text-muted">{saved ? STARTER_TEXT.savedText : text}</p>
    {beyond && <><form role="search" onSubmit={submit} className="mt-5 flex flex-wrap gap-2">
      <label className="relative min-w-0 flex-1 basis-60">
        <span className="sr-only">Search for an artist</span>
        <Search className="pointer-events-none absolute left-3.5 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
        <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} maxLength={100} placeholder="Artists, songs or albums"
          className="min-h-11 w-full rounded-full bg-elevated pl-10 pr-4 text-sm placeholder:text-muted focus-visible:outline-2 focus-visible:outline-mint" />
      </label>
      <button type="submit" className="min-h-11 rounded-full bg-mint px-5 text-sm font-bold text-mint-ink hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint">Search</button>
    </form>
    <BringMusic />
    <Link href="/app/library" className="mt-4 inline-flex min-h-11 items-center rounded-full px-1 text-sm font-semibold text-muted hover:text-fg hover:underline">Browse your library</Link></>}
    <PluginHint />
  </section>;
}

/** Where `recent` keeps this page. */
const HOME = "home";
type HomeState = { data?: HomeData; error?: string };
const refreshDelayMs = 1200;
const focusStaleMs = 30_000;

/** Member Home: greeting, quick picks and shelves, refreshed quietly when the library or likes change. */
export function BrowserHome({ loader = loadHome }: { loader?: typeof loadHome }) {
  const [state, setState] = useState<HomeState>(() => ({ data: loader === loadHome ? recall<HomeData>(HOME) : undefined }));
  const [retry, setRetry] = useState(0);
  const controller = useRef<AbortController | null>(null);
  const loadedAt = useRef(0);
  const timer = useRef<number | undefined>(undefined);
  const { entries } = useImports();
  const readyCount = useMemo(() => Object.values(entries).filter((entry) => entry.playable).length, [entries]);
  const lastReady = useRef(readyCount);

  const load = useCallback((silent: boolean) => {
    controller.current?.abort();
    const current = new AbortController();
    controller.current = current;
    if (!silent) setState((previous) => previous.data ? previous : {});
    const remember = rememberLater();
    void loader(current.signal).then((data) => {
      if (current.signal.aborted) return;
      if (loader === loadHome) remember(HOME, data);
      loadedAt.current = Date.now();
      rememberListening(data.quickPicks.flatMap((tile) => tile.imageUrl ? [tile.imageUrl] : []));
      setState({ data });
    }).catch((error: unknown) => {
      if (current.signal.aborted) return;
      // A failed background refresh keeps the shelves already on screen.
      setState((previous) => previous.data ? previous : { error: error instanceof Error ? error.message : "Home couldn’t load. Try again." });
    });
  }, [loader]);

  const refreshSoon = useCallback(() => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => { if (document.visibilityState !== "hidden") load(true); }, refreshDelayMs);
  }, [load]);

  useEffect(() => {
    queueMicrotask(() => load(false));
    return () => { controller.current?.abort(); window.clearTimeout(timer.current); };
  }, [load, retry]);

  useEffect(() => {
    const focus = () => { if (loadedAt.current && Date.now() - loadedAt.current > focusStaleMs) refreshSoon(); };
    window.addEventListener("focus", focus);
    window.addEventListener("mint:music-changed", refreshSoon);
    window.addEventListener("mint:likes-changed", refreshSoon);
    return () => {
      window.removeEventListener("focus", focus);
      window.removeEventListener("mint:music-changed", refreshSoon);
      window.removeEventListener("mint:likes-changed", refreshSoon);
    };
  }, [refreshSoon]);

  useEffect(() => {
    if (readyCount > lastReady.current) refreshSoon();
    lastReady.current = readyCount;
  }, [readyCount, refreshSoon]);

  const { words } = useTheme().theme;
  const { greeting } = homeMood(new Date().getHours());
  const data = state.data;
  const empty = !!data && !data.quickPicks.length && !data.shelves.length;
  return <div className="home-feed pb-8">
    <ListeningHeader home />
    <header className="relative flex flex-wrap items-end justify-between gap-4 pb-5 pt-2">
      {words.greeting ? <div className="home-title"><h1 className="text-4xl font-extrabold tracking-tight sm:text-5xl">{words.greeting}</h1><p>{greeting}</p></div>
        : <h1 className="text-4xl font-extrabold tracking-tight sm:text-5xl">{greeting}</h1>}
      <FeatureBell className="absolute right-0 top-2" />
    </header>
    <Invites />
    <ListeningNow />
    <PlanCard />
    <WrappedBanner />
    {data ? empty ? <><FeatureHomeCards alone /><HomeStart /><StationShelf /></> : <HomeContent data={data} />
      : state.error ? <div role="alert" className="py-10">
        <p className="max-w-prose text-warn">{state.error}</p>
        <button type="button" onClick={() => setRetry((value) => value + 1)}
          className="mt-4 min-h-11 rounded-full bg-elevated px-5 font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">Try again</button>
      </div> : <HomeSkeleton />}
  </div>;
}
