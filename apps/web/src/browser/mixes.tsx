import { useEffect, useMemo, useState } from "react";
import type { TrackView } from "@mint/core/events";
import { mixFor, mixPath, playsAtOnce, type Mix } from "@mint/client/home";
import { blocked } from "@mint/client/taste";
import { FeatureCard } from "@/components/app/feature-card";
import { useLikes } from "@/components/app/likes-store";
import { MintCover } from "@/components/app/mint-cover";
import { CollectionHeader, MusicTrackList, PlaylistActions, PlaylistByline } from "@/components/app/music-track-list";
import { usePageWash } from "@/components/app/page-wash";
import { usePlayer } from "@/components/app/player";
import { useToast } from "@/components/ui/toast";
import { shuffled } from "@/lib/browser-catalog";
import { musicRequest } from "@/lib/music-client";
import { trackPlayerItem } from "@/lib/player-protocol";
import { getShuffleMode } from "@/lib/shuffle-mode";
import { spreadShuffled } from "@mint/client/queue";
import { stationContext, type StationDetail, type StationSong } from "@mint/client/stations";
import type { Recap } from "@mint/client/wrapped";
import { LoadError, Skeleton } from "./catalog-pages";
import { errorMessage } from "./playlist-actions";
import { useImportStore } from "./imports";
import { StationView } from "./stations";
import { stationRow } from "./stations-api";
import { MixChoices, RecapStory, ShareRecap } from "./recap";
import { totalDuration } from "./playlist-detail";

type Loaded = Recap & { items: { track: TrackView; reason: string }[] };
const loadMix = (id: Mix["id"], choice?: string) => musicRequest<Loaded>(mixPath(id, choice).replace("/api/music/", ""));

const loadWeekly = () => musicRequest<{ songs: StationSong[] }>("weekly").then(({ songs }) => songs);

/** Home's row of playlists made for this listener. */
export function MixCards({ mixes }: { mixes: readonly Mix[] }) {
  const player = usePlayer();
  const store = useImportStore();
  const { showToast } = useToast();
  const [starting, setStarting] = useState("");
  if (!mixes.length) return null;
  const play = async (mix: Mix) => {
    setStarting(mix.id);
    try {
      if (mix.id === "weekly") {
        const rows = (await loadWeekly()).map((song) => ({ song: stationRow(song), context: stationContext(song) }));
        if (rows.length) store?.playSet(rows.map((row) => row.song), (song) => rows.find((row) => row.song.videoId === song.videoId)!.context);
        else showToast(mix.empty);
        return;
      }
      const songs = (await loadMix(mix.id)).items.map(({ track }) => track);
      if (songs.length) await player?.command({ action: "items", items: songs.map(trackPlayerItem) });
      else showToast(mix.empty);
    } catch { showToast(`Couldn’t play ${mix.title}. Try again.`, "error"); }
    finally { setStarting(""); }
  };
  return <section aria-labelledby="home-mixes" className="mt-10">
    <h2 id="home-mixes" className="mb-4 text-xl font-bold sm:text-2xl">Made for you</h2>
    <ul className="-mx-[var(--space-page-gutter,0px)] flex snap-x scroll-px-[var(--space-page-gutter,0px)] gap-3 overflow-x-auto px-[var(--space-page-gutter,0px)] [scrollbar-width:none] sm:gap-4">
      {mixes.map((mix) => <FeatureCard key={mix.id} kicker="Made for you" title={mix.title} text={mix.text} colors={mix.colors} href={`/app/discover/mixes?mode=${mix.id}`}
        play={playsAtOnce(mix) ? { onPlay: () => void play(mix), pending: starting === mix.id, disabled: !player?.ready || !!starting } : undefined}
        art={<MintCover cover={mix.cover} className="rounded-xl shadow-floating" />} />)}
    </ul>
  </section>;
}

/** A mix: the playlist page with a generated cover. */
export function MixPage({ id }: { id: string }) {
  const mix = mixFor(id);
  return mix.id === "weekly" ? <WeeklyPage mix={mix} /> : <LibraryMix mix={mix} />;
}

/** Songs that mostly aren't in Mint yet, so the page works like a station. */
function WeeklyPage({ mix }: { mix: Mix }) {
  const [loaded, setLoaded] = useState<StationSong[] | null>(null);
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const { blocks } = useLikes();
  useEffect(() => {
    let active = true;
    void loadWeekly().then((songs) => { if (active) setLoaded(songs); }, (failure: unknown) => { if (active) setError(errorMessage(failure)); });
    return () => { active = false; };
  }, [attempt]);
  const station = useMemo((): StationDetail | null => {
    if (!loaded) return null;
    const songs = loaded.filter((song) => !blocked(blocks, { id: song.library?.trackId, artist: song.artist }));
    return { id: mix.id, kind: "station", title: mix.title, subtitle: "", description: mix.text, category: "", cover: mix.cover, artworkUrl: null, saved: false, savedAt: null,
      total: songs.length, durationSec: songs.every((song) => song.durationSec) ? songs.reduce((sum, song) => sum + song.durationSec!, 0) : 0, waiting: 0, songs };
  }, [loaded, blocks, mix]);
  if (!station) return error ? <LoadError message={error} onRetry={() => { setError(""); retry((count) => count + 1); }} /> : <Skeleton label={`Loading ${mix.title}`} />;
  return <StationView station={station} personal />;
}

function LibraryMix({ mix }: { mix: Mix }) {
  const player = usePlayer();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [period, setPeriod] = useState<string>();
  const [attempt, retry] = useState(0);
  // A song blocked from its menu leaves the mix at once.
  const { blocks } = useLikes();
  const items = useMemo(() => loaded?.items.filter(({ track }) => !blocked(blocks, track)) ?? null, [loaded, blocks]);
  const songs = useMemo(() => items?.map(({ track }) => track) ?? null, [items]);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    void loadMix(mix.id, period).then((next) => { if (active) { setLoaded(next); setError(""); } }, (failure: unknown) => { if (active) { setLoaded(null); setError(errorMessage(failure)); } });
    return () => { active = false; };
  }, [mix.id, period, attempt]);
  usePageWash(mix.colors[0], mix.colors[1], mix.colors[0]);
  const recap = mix.id === "recap";
  const entries = useMemo(() => items?.map(({ track, reason }) => ({ key: track.id, track, reason: recap ? reason : undefined })) ?? [], [items, recap]);
  if (!songs) return error ? <LoadError message={error} onRetry={() => { setError(""); retry((count) => count + 1); }} /> : <Skeleton label={`Loading ${mix.title}`} />;
  const seconds = songs.reduce((sum, song) => sum + (song.durationSec ?? 0), 0);
  const play = (shuffle: boolean) => void player?.command({ action: "items", items: (!shuffle ? songs
    : getShuffleMode() === "spread" ? spreadShuffled(songs, (song) => song.artist) : shuffled(songs)).map(trackPlayerItem) });
  return <section className="mx-auto max-w-6xl">
    <CollectionHeader title={mix.title} artwork={<MintCover cover={mix.cover} />} description={mix.text}
      eyebrow={<p className="text-sm font-semibold text-muted">Made for you</p>}
      metadata={<PlaylistByline name="Mint" songs={songs.length} duration={seconds ? totalDuration(seconds) : null} />} />
    <PlaylistActions title={mix.title} disabled={!player?.ready || !songs.length} onPlay={() => play(false)} onShuffle={() => play(true)}>{recap && loaded?.report && <ShareRecap report={loaded.report} period={loaded.period} />}</PlaylistActions>
    {mix.choices && loaded && <MixChoices choices={mix.choices} shown={period ?? loaded.period} busy={!!period && period !== loaded.period} onPick={setPeriod} />}
    {recap && loaded && <RecapStory recap={loaded} />}
    {songs.length ? <MusicTrackList entries={entries} playAsQueue hearts label={`Songs in ${mix.title}`} searchLabel="Search in playlist" /> : <p className="py-4 text-muted">{mix.empty}</p>}
  </section>;
}
