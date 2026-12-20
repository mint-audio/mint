import { Artwork } from "@/components/artwork";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Heart } from "lucide-react";
import { homeStations, stationsHere, stationContext, stationKind, stationLine, stationShelves, tileColors, type Station, type StationDetail } from "@mint/client/stations";
import { useActionMenu } from "@/components/app/action-menu";
import { usePageWash } from "@/components/app/page-wash";
import { MintCover } from "@/components/app/mint-cover";
import { CollectionHeader, PlaylistActions, PlaylistByline } from "@/components/app/music-track-list";
import { usePlayer } from "@/components/app/player";
import { Shelf, Tile } from "@/components/app/shelf";
import { useToast } from "@/components/ui/toast";
import { shuffled } from "@/lib/browser-catalog";
import { useBrowserActions } from "@/lib/browser-actions";
import { spreadShuffled } from "@mint/client/queue";
import { getShuffleMode } from "@/lib/shuffle-mode";
import { shareItem } from "@/lib/share-link";
import { LoadError } from "./catalog-pages";
import type { ImportSong } from "./import-store";
import { useImportStore } from "./imports";
import { useSources } from "./sources";
import Link from "./link";
import { errorMessage } from "./playlist-actions";
import { totalDuration } from "./playlist-detail";
import { SongTrackList } from "./song-track-list";
import { loadStation, stationHref, stationRow, stationStore } from "./stations-api";

/** All stations, shared by Home, the hub and the library. */
export function useStations() {
  useBrowserActions();
  useEffect(() => { void stationStore.load(); }, []);
  const { catalog } = useSources(), stations = stationStore.list();
  return useMemo(() => stations && stationsHere(stations, catalog), [stations, catalog]);
}

function StationTile({ station }: { station: Station }) {
  const href = stationHref(station.id);
  const { showToast } = useToast();
  return <Tile href={href} title={station.title} menu={() => [{ label: station.saved ? "Remove from Your Library" : "Save to Your Library",
    onSelect: () => void stationStore.toggle(station.id).catch((failure: unknown) => showToast(errorMessage(failure), "error")) }]}>
    <div className="media-art relative"><MintCover cover={station.cover} className="shadow-floating" /></div>
    <Link href={href} className="media-title mt-2 block truncate rounded text-sm font-semibold focus-visible:outline-2 focus-visible:outline-mint">
      <span className="absolute inset-0" aria-hidden="true" />{station.title}
    </Link>
    <p className="media-sub mt-0.5 truncate text-xs text-muted">{stationLine(station)}</p>
  </Tile>;
}

/** A bright tile in the station's own colours, with a little album from inside it. */
function BrowseTile({ station }: { station: Station }) {
  const { cover, artworkUrl } = station;
  const [from, to] = tileColors(cover);
  return <li><Link href={stationHref(station.id)} style={{ backgroundImage: `linear-gradient(135deg, ${from}, ${to})` }}
    className="browse-tile group relative flex aspect-[4/3] w-full overflow-hidden rounded-2xl p-4 text-lg leading-tight font-extrabold tracking-tight text-white shadow-floating brightness-[.82] saturate-[.85] transition duration-200 hover:-translate-y-0.5 hover:brightness-95 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint motion-reduce:transition-none motion-reduce:hover:translate-y-0 sm:aspect-[16/10] sm:text-xl">
    <span className="relative z-10 line-clamp-2">{station.title}</span>
    <span aria-hidden className="browse-art absolute -right-3 -bottom-3 w-[40%] rotate-[25deg] overflow-hidden rounded-md shadow-[0_6px_18px_rgb(0_0_0/0.45)] transition duration-300 group-hover:rotate-[20deg] group-hover:scale-105 motion-reduce:transition-none">
      {artworkUrl ? <Artwork track={{ artworkUrl: artworkUrl.replace("=w544-h544", "=w226-h226") }} className="w-full rounded-none" /> : <MintCover cover={{ ...cover, title: "", caption: "" }} className="cover-swatch" />}
    </span>
  </Link></li>;
}

/** Everything to browse, charts included: one grid of tiles for each group. */
export function StationGroups({ quiet = false }: { /** Says nothing when there are none. */ quiet?: boolean }) {
  const stations = useStations();
  if (!stations) return stationStore.error ? <LoadError message={stationStore.error} onRetry={() => void stationStore.load(true)} />
    : <div role="status" aria-label="Loading stations" className={`mt-10 ${tiles}`}>{Array.from({ length: 12 }, (_, key) => <div key={key} className="aspect-[4/3] animate-pulse rounded-2xl bg-white/10 motion-reduce:animate-none sm:aspect-[16/10]" />)}</div>;
  return <>
    {stationShelves(stations).map(({ title, stations: items }) => <section key={title} aria-label={title} className="mt-10">
      <h2 className="mb-4 text-xl font-bold sm:text-2xl">{title}</h2>
      <ul className={tiles}>{items.map((station) => <BrowseTile key={station.id} station={station} />)}</ul>
    </section>)}
    {!stations.length && !quiet && <p className="py-10 text-muted">There are no stations yet.</p>}
  </>;
}
const tiles = "grid grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-4 lg:grid-cols-4 2xl:grid-cols-5";

/** One shelf of stations for Home; the rest are in Search. */
export function StationShelf() {
  const stations = useStations();
  if (!stations?.length) return null;
  return <Shelf id="stations" title="Stations" href="/app/stations">
    {homeStations(stations).map((station) => <StationTile key={station.id} station={station} />)}
  </Shelf>;
}

export function StationsHub() {
  return <div className="mx-auto max-w-[100rem] pb-8">
    <h1 className="pt-2 text-3xl font-extrabold tracking-tight sm:text-5xl">Stations</h1>
    <StationGroups />
  </div>;
}

/** A station, mixtape or chart: the playlist page with a generated cover. */
export function StationPage({ id }: { id: string }) {
  const [station, setStation] = useState<StationDetail | null>(null);
  const [error, setError] = useState("");
  const load = useCallback(() => loadStation(id).then((next) => { setStation(next); setError(""); }, (failure: unknown) => setError(errorMessage(failure))), [id]);
  useEffect(() => { void load(); void stationStore.load().then(() => stationStore.opened(id)); }, [load, id]);
  // Songs still being looked up arrive a few at a time.
  const waiting = station?.waiting ?? 0;
  useEffect(() => {
    if (!waiting) return;
    const timer = window.setInterval(() => { if (document.visibilityState === "visible") void load(); }, 5000);
    return () => window.clearInterval(timer);
  }, [waiting, load]);
  if (!station) return error ? <LoadError message={error} onRetry={() => void load()} /> : <StationSkeleton />;
  return <StationView station={station} />;
}

/** `personal` for a list Mint made for this listener, which can't be saved like a station. */
export function StationView({ station, personal = false }: { station: StationDetail; personal?: boolean }) {
  const store = useImportStore();
  const player = usePlayer();
  const { showToast } = useToast();
  useBrowserActions();
  const rows = useMemo(() => station.songs.map((song) => ({ song: stationRow(song), context: stationContext(song), pending: !!song.pending })), [station.songs]);
  const songs = useMemo(() => rows.map((row) => row.song), [rows]);
  useEffect(() => { if (songs.length) store?.seed(songs); }, [store, songs]);
  const latest = useRef(rows);
  useEffect(() => { latest.current = rows; });
  const context = (song: ImportSong) => latest.current.find((row) => row.song.videoId === song.videoId)?.context ?? { query: song.title };
  const ready = songs.filter((song) => song.videoId);
  const play = (shuffle: boolean) => store?.playSet(!shuffle ? ready : getShuffleMode() === "spread" ? spreadShuffled(ready, (song) => song.album ?? "") : shuffled(ready), context);
  const saved = stationStore.has(station.id);
  const save = () => void stationStore.toggle(station.id)
    .then((now) => showToast(now ? "Saved to Your Library" : "Removed from Your Library", "success"), (failure: unknown) => showToast(errorMessage(failure), "error"));
  const addAll = async () => {
    showToast(`Adding ${ready.length} ${ready.length === 1 ? "song" : "songs"} to your library`, "success");
    for (const song of ready) await store?.add(song, context(song));
  };
  const more = useActionMenu(station.title, [
    { label: "Add all songs to library", onSelect: () => void addAll(), disabled: !ready.length },
    shareItem(station.title, stationHref(station.id), showToast),
  ]);
  const disabled = !player?.ready || !ready.length;
  usePageWash(station.cover.accent, station.cover.paper, station.cover.accent);
  return <section className="mx-auto max-w-6xl">
    <CollectionHeader title={station.title} artwork={<MintCover cover={station.cover} />}
      eyebrow={<p className="text-sm font-semibold text-muted">{personal ? "Made for you" : <Link href="/app/stations" className="hover:underline">{stationKind(station)}</Link>}</p>}
      description={[station.subtitle, station.description].filter(Boolean).join(station.subtitle.match(/[.!?]$/) ? " " : ". ")}
      metadata={<PlaylistByline name="Mint" songs={station.total} duration={station.durationSec > 0 ? totalDuration(station.durationSec) : null} />} />
    <PlaylistActions title={station.title} disabled={disabled} onPlay={() => play(false)} onShuffle={() => play(true)}>
      {!personal && <button type="button" aria-pressed={saved} aria-label={saved ? `Remove ${station.title} from Your Library` : `Save ${station.title} to Your Library`} onClick={save}
        className={`grid size-11 place-items-center rounded-full hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint ${saved ? "text-mint" : "text-muted hover:text-fg"}`}>
        <Heart className="size-6" fill={saved ? "currentColor" : "none"} aria-hidden /></button>}
      {more.trigger({ className: "sm:opacity-100" })}{more.menu}
      {station.waiting > 0 && <span role="status" className="text-sm text-muted">{station.songs.length ? `Finding ${station.waiting} more ${station.waiting === 1 ? "song" : "songs"}…` : "Filling this station…"}</span>}
    </PlaylistActions>
    {rows.length ? <SongTrackList label={`Songs in ${station.title}`} rows={rows} context={context} /> : <p className="py-4 text-muted">No songs here yet.</p>}
  </section>;
}

function StationSkeleton() {
  return <section role="status" aria-label="Loading station" className="mx-auto max-w-6xl animate-pulse motion-reduce:animate-none">
    <div className="collection-hero mb-6"><div className="collection-hero-art bg-elevated" />
      <div className="grid flex-1 gap-3"><div className="h-12 w-2/3 rounded bg-elevated" /><div className="h-4 w-1/3 rounded bg-elevated" /></div></div>
    {Array.from({ length: 8 }, (_, key) => <div key={key} className="my-3 h-12 rounded bg-elevated" />)}
  </section>;
}
