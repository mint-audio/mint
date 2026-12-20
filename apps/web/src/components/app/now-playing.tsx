"use client";

import { useEffect, useLayoutEffect, useRef, useState, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import Link from "@/browser/link";
import { ChevronDown, ListMusic, Mic2, MoreHorizontal, Settings2, Volume2, X } from "lucide-react";
import { PlayerDevices } from "./player-devices";
import { JamButton } from "./jam-button";
import { JamReactions } from "./jam-reactions";
import { Artwork, ArtworkAtmosphere } from "../artwork";
import type { PlayerCommand, PlayerItem, PlayerState } from "@/lib/player-protocol";
import { LyricsOverlay, LyricsPanel, PlayerQueue, useCompactViewport, useWideViewport } from "./player-panels";
import { AlbumLink, ArtistLink } from "./music-links";
import { MusicItem } from "./music-item";
import { LikeButton } from "./like-button";
import { likeableTrack } from "./likes-store";
import { FeaturePanels, useFeatureTab } from "@/browser/features/panel";
import { NowPlayingCards } from "./now-playing-cards";
import { PlaybackControls, SeekControl } from "./player-controls";
import { usePlayerKeys } from "./player-keys";
import { useLook } from "@/lib/look";
import { BeatLight, useSongShape } from "./song-shape";
import { useAccountPlayback } from "./account-playback";
import { useCast } from "@/lib/cast";
import { useJamBadge } from "@/lib/jam-bridge";
import { SongVideoSwitch, useMusicVideo, VideoScreen } from "./music-video";
import { getTabTargetIndex } from "@/components/ui/interactive";
import { END_OF_SONG, sleepLabel } from "@mint/client/sleep";

type Panel = "queue" | "lyrics" | "feature";
const usual = [
  { id: "queue", label: "Queue", icon: ListMusic },
  { id: "lyrics", label: "Lyrics", icon: Mic2 },
] as const;

export function NowPlaying({
  state, ready, command, panel, setPanel, interactive, devicesEnabled = true, onCollapse, onPointerDown, onPointerMove, onPointerUp, onPointerCancel,
  onLostPointerCapture, onClickCapture, onMore,
}: {
  state: PlayerState; ready: boolean; command: (command: PlayerCommand) => Promise<boolean>;
  panel: Panel | null; setPanel: (panel: Panel | null) => void;
  interactive: boolean;
  devicesEnabled?: boolean;
  onCollapse: () => void;
  onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerUp: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerCancel: (event: ReactPointerEvent<HTMLElement>) => void;
  onLostPointerCapture: (event: ReactPointerEvent<HTMLElement>) => void;
  onClickCapture: (event: ReactMouseEvent<HTMLElement>) => void;
  onMore: (track: PlayerItem, button: HTMLButtonElement) => void;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  const page = useRef<HTMLElement>(null);
  const collapse = () => { page.current?.scrollTo({ top: 0 }); onCollapse(); };
  const dialog = useRef<HTMLDivElement>(null);
  const wide = useWideViewport(), featureTab = useFeatureTab();
  const tabs = featureTab ? [...usual, featureTab] : usual;
  const account = useAccountPlayback();
  const mirror = account && !account.here ? account : null;
  // Lyrics follow the song that is on, wherever it plays.
  const shown = mirror?.state ?? state, act = mirror?.control ?? command;
  const selected = (panel === "feature" && !featureTab ? null : panel) ?? (wide ? (shown.track?.type === "track" ? "lyrics" : "queue") : null);
  const [visited, setVisited] = useState<Panel[]>(panel ? [panel] : []);
  const select = (next: Panel | null) => {
    setPanel(next);
    if (next) setVisited((previous) => previous.includes(next) ? previous : [...previous, next]);
  };
  // Only for the song playing here, and only while the player is open; closing it leaves just the song.
  const screen = useRef<HTMLVideoElement>(null);
  const song = useRef({ state, command });
  useLayoutEffect(() => { song.current = { state, command }; });
  // A video pauses the song, which in a Jam would pause it for everyone.
  const jam = useJamBadge();
  const video = useMusicVideo(interactive && !mirror && !jam.active && state.track?.type === "track" ? state.track.id : null);
  const [clock, setClock] = useState({ playing: true, time: 0, duration: 0 });
  // The controls drive whatever is on: another device, the video or the song.
  const view = mirror?.state ?? (video.showing ? { ...state, ...clock } : state);
  const ontoNext = async () => { await command({ action: "next" }); video.choose(false); await command({ action: "resume" }); };
  useEffect(() => { if (state.slept) screen.current?.pause(); }, [state.slept]);
  const transport = mirror?.control ?? (video.showing ? async (asked: PlayerCommand) => {
    const shown = screen.current;
    if (shown && (asked.action === "toggle" || asked.action === "pause" || asked.action === "resume")) {
      if (asked.action === "resume" || (asked.action === "toggle" && shown.paused)) await shown.play().catch(() => undefined);
      else shown.pause();
      return true;
    }
    if (shown && asked.action === "seek") { shown.currentTime = asked.value / 1000; return true; }
    if (asked.action === "next") { await ontoNext(); return true; }
    if (asked.action === "previous" && shown && shown.currentTime > 3) { shown.currentTime = 0; return true; }
    return command(asked);
  } : command);
  usePlayerKeys(interactive, view, transport);
  const track = view.track;
  const { coverBeat } = useLook();
  const shape = useSongShape(interactive && track?.type === "track" ? track.id : null);
  const place = mirror?.deviceName ?? (account?.here ? account.deviceName : null);
  const where = place && track ? `${view.playing ? "Playing" : "Paused"} on ${place}` : view.playing ? "Playing" : "Paused";
  const preview = (milliseconds: number | null) => (mirror ?? account)?.preview(milliseconds);
  const compact = useCompactViewport();
  // Phones always read lyrics full screen; a wide screen does once someone taps Sing.
  const [stage, setStage] = useState(false);
  const lyricsFullScreen = interactive && (compact || stage) && selected === "lyrics" && Boolean(track);
  // The voice can only be turned down in a song that is playing here.
  const { speaker } = useCast(), canSing = !mirror && !video.showing && !speaker;
  useEffect(() => {
    if (!interactive) return;
    heading.current?.focus({ preventScroll: true });
    const trap = (event: KeyboardEvent) => {
      if (event.key !== "Tab" || !dialog.current || (event.target instanceof Element && event.target.closest('dialog[open],[role="menu"]'))) return;
      const focusable = Array.from(dialog.current.querySelectorAll<HTMLElement>(
        'a[href],button:not(:disabled),input:not(:disabled),[tabindex]:not([tabindex="-1"])',
      )).filter((element) => element.tabIndex >= 0 && element.getClientRects().length > 0 && !element.closest("[hidden],[inert]"));
      if (!focusable.length) { event.preventDefault(); dialog.current.focus(); return; }
      const first = focusable[0];
      const last = focusable.at(-1);
      const activeIndex = focusable.indexOf(document.activeElement as HTMLElement);
      if (event.shiftKey && (activeIndex === 0 || activeIndex < 0)) {
        event.preventDefault(); last?.focus();
      } else if (!event.shiftKey && (activeIndex === focusable.length - 1 || activeIndex < 0)) {
        event.preventDefault(); first?.focus();
      }
    };
    document.addEventListener("keydown", trap);
    return () => document.removeEventListener("keydown", trap);
  }, [interactive]);
  return <div
    ref={dialog}
    role="dialog"
    aria-modal={interactive}
    aria-label="Now Playing"
    aria-hidden={!interactive}
    tabIndex={-1}
    data-player-drag-surface
    className="player-sheet"
    onPointerDown={onPointerDown}
    onPointerMove={onPointerMove}
    onPointerUp={onPointerUp}
    onPointerCancel={onPointerCancel}
    onLostPointerCapture={onLostPointerCapture}
    onClickCapture={onClickCapture}
  >
    {track && <div className="player-transition-artwork player-drag-region" data-player-drag-region aria-hidden>
      <Artwork track={{ artworkUrl: track.thumb ?? "" }} eager className="now-playing-art w-full" />
    </div>}
    <div className="player-sheet-content" inert={!interactive}>
    <main ref={page} id="listening-content" tabIndex={-1} {...(compact ? { "data-player-sheet-scroll": true } : {})} aria-label="Now playing" data-panel-open={selected ? true : undefined} className="now-playing music-atmosphere relative flex flex-col overflow-hidden">
    <ArtworkAtmosphere src={track?.thumb} page />
    <header data-player-drag-region className="now-playing-header player-drag-region relative flex shrink-0 items-center justify-between gap-3 px-3 pt-4 sm:px-8">
      <button type="button" onClick={collapse} aria-label="Collapse now playing" className="order-first inline-flex size-11 items-center justify-center gap-2 rounded-full text-fg hover:bg-hover sm:order-last sm:w-auto sm:px-3 sm:text-sm sm:text-muted sm:hover:text-fg">
        <ChevronDown className="size-7 sm:size-4" /><span className="hidden sm:inline">Collapse</span>
      </button>
      <h1 ref={heading} tabIndex={-1} className={video.offered ? "sr-only" : "rounded text-xs font-bold tracking-[0.14em] uppercase focus-visible:outline focus-visible:outline-2 focus-visible:outline-mint max-sm:flex-1 max-sm:text-center max-sm:text-sm max-sm:normal-case max-sm:tracking-normal"}>Now Playing</h1>
      {video.offered && <SongVideoSwitch video={video} />}
      <div className="flex items-center gap-1">
        <Link href="/app/settings?section=playback" aria-label="Playback and sound settings" className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg max-sm:hidden"><Settings2 className="size-5" /></Link>
        <JamButton className="max-sm:hidden" />
        <PlayerDevices available={devicesEnabled} className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg max-sm:hidden" />
        {track && <button type="button" aria-label={`More options for ${track.title}`} aria-haspopup="menu" onClick={(event) => onMore(track, event.currentTarget)}
          className="grid size-11 place-items-center rounded-full text-fg hover:bg-hover sm:hidden"><MoreHorizontal className="size-6" /></button>}
      </div>
    </header>
    {!track ? <div className="mx-auto max-w-md px-6 py-20 text-center">
      <ListMusic className="mx-auto mb-5 size-10 text-muted" />
      <h2 className="text-2xl font-bold">Nothing playing</h2>
      <p className="mt-3 text-sm leading-relaxed text-muted">Pick a song to start listening.</p>
      <Link href="/app/library" className="mt-6 inline-flex min-h-11 items-center rounded-full bg-mint px-6 font-semibold text-mint-ink hover:bg-mint-strong">Browse music</Link>
    </div> : <div className="now-playing-grid">
      <section aria-label="Current song" data-player-sheet-scroll className="now-playing-song mx-auto flex w-full min-w-0 max-w-lg flex-col px-5 pb-6 pt-5 sm:px-8">
        <MusicItem item={track} data-player-drag-surface data-paused={!view.playing && !view.loading || undefined} className="player-expanded-artwork mx-auto w-full max-w-[min(38dvh,23rem)] xl:max-w-[min(48dvh,28rem)]"><Artwork key={track.thumb ?? track.id} track={{ artworkUrl: track.thumb ?? "" }} eager className="now-playing-art w-full rounded-lg shadow-[0_16px_40px_-16px_#000]" />
          {/* Another device's position arrives too late to keep time with. */}
          {coverBeat && !mirror && !video.showing && <BeatLight shape={shape} state={state} />}
          {video.showing && <VideoScreen key={track.id} trackId={track.id} title={track.title} song={song} volume={state.volume} element={screen} onClock={setClock}
            onEnded={() => void (state.sleepAt === END_OF_SONG ? command({ action: "sleep", value: 0 }) : ontoNext())} onFail={() => video.choose(false)} />}
        </MusicItem>
        <JamReactions open={interactive} />
        <div data-player-drag-surface className="now-playing-identity mt-6 flex items-start justify-between gap-3">
          <div className="min-w-0">
            <h2 className="now-playing-title break-words font-extrabold tracking-tight">{track.title}</h2>
            <p className="mt-2 break-words text-base text-muted"><ArtistLink item={track} /></p>
            {place && <p className="mt-1 text-sm font-medium text-mint">{view.playing ? "Playing" : "Paused"} on {place}</p>}
            {track.album && <p className="mt-1 truncate text-sm text-faint max-sm:hidden"><AlbumLink item={track} /></p>}
          </div>
          <div className="flex shrink-0 items-center">
            {track.type === "track" && likeableTrack(track.id) && <LikeButton key={track.id} target={{ trackId: track.id }} title={track.title} />}
            <button type="button" aria-label={`More options for ${track.title}`} aria-haspopup="menu" onClick={(event) => onMore(track, event.currentTarget)}
              className="grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg max-sm:hidden"><MoreHorizontal className="size-5" /></button>
          </div>
        </div>
      </section>
      <section aria-label="Queue and lyrics" className="now-playing-panels min-h-0 min-w-0">
        <div role="tablist" aria-label="Queue and lyrics" className="now-playing-tabs sticky top-0 z-10 flex shrink-0 items-center gap-1 px-4 sm:px-6">
          {tabs.map(({ id, label, icon: Icon }, index) => <button key={id} type="button" role="tab" id={`listening-${id}`} aria-selected={selected === id} aria-controls={`listening-panel-${id}`} tabIndex={selected === id || (!selected && index === 0) ? 0 : -1}
            onClick={() => select(selected === id && !wide ? null : id)} onKeyDown={(event) => {
              const target = getTabTargetIndex(tabs.map(() => ({ disabled: false })), index, event.key);
              if (target === undefined) return;
              const next = tabs[target];
              if (!next) return;
              event.preventDefault(); select(next.id);
              document.getElementById(`listening-${next.id}`)?.focus();
            }} className={`relative inline-flex min-h-14 flex-1 items-center justify-center gap-2 px-2 text-sm font-bold transition-colors hover:text-fg ${selected === id ? "text-fg" : "text-muted"}`}>
            <Icon className="size-4" />{label}
            {selected === id && <span className="absolute inset-x-3 bottom-0 h-0.5 bg-mint" />}
          </button>)}
          {selected && <button type="button" aria-label="Close queue and lyrics" onClick={() => {
            select(null); document.getElementById(`listening-${selected}`)?.focus();
          }} className="grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint"><X className="size-5" aria-hidden /></button>}
        </div>
        {tabs.map(({ id, label }) => <div key={id} id={`listening-panel-${id}`} role="tabpanel" aria-labelledby={`listening-${id}`} hidden={selected !== id}
          {...id !== "lyrics"
            ? { tabIndex: 0, "data-player-sheet-scroll": true, className: "player-sheet-scroll min-h-0 flex-1 overflow-y-auto px-5 py-5 scrollbar-thin sm:px-8" }
            : { className: "flex min-h-0 flex-1 flex-col" }} aria-label={label}>
          {(visited.includes(id) || selected === id) && (id === "queue" ? <PlayerQueue state={state} command={command} shown={selected === id} />
            : id === "feature" ? !compact && <FeaturePanels song={shown.track?.type === "track" ? shown.track.id : undefined} />
            : !compact && <LyricsPanel state={shown} command={act} canSing={canSing} onSing={() => setStage(true)} />)}
        </div>)}
      </section>
    </div>}
    {track && <footer aria-label="Now playing controls" className="now-playing-controls shrink-0 px-5 pb-3 pt-1">
      <SeekControl key={track.queueId ?? track.id} state={view} ready={mirror ? true : ready} command={transport} previewMs={mirror?.scrubMs ?? account?.scrubMs} onPreview={preview} stacked shape={video.showing ? null : shape} />
      <PlaybackControls state={view} ready={mirror ? true : ready} command={transport} expanded />
      <div className="mt-2 flex items-center justify-between gap-4">
        <div className="flex min-w-0 items-center gap-2 sm:contents">
          <JamButton className="text-fg sm:hidden" />
          <PlayerDevices available={devicesEnabled} className="grid size-11 shrink-0 place-items-center rounded-full text-fg hover:bg-hover sm:hidden" />
          <p className="truncate text-xs text-muted" role="status">{video.preparing ? "Getting the video…" : video.failed ? "The video isn’t available right now." : view.transitioning ? "Blending into the next song" : view.sleepAt ? `${where} · Sleep timer: ${sleepLabel(view.sleepAt)}` : where}</p>
        </div>
        <label className="player-volume-group flex w-32 shrink-0 items-center gap-2 max-sm:hidden">
          <Volume2 className="size-4 shrink-0 text-muted" aria-hidden /><span className="sr-only">Volume</span>
          <input aria-label="Volume" type="range" min="0" max="100" value={view.volume} disabled={mirror ? false : !ready}
            style={{ "--seek-progress": `${view.volume}%` } as React.CSSProperties}
            onChange={(event) => void transport({ action: "volume", value: Number(event.target.value) })} className="player-seek player-volume h-8 min-w-0 w-full" />
        </label>
      </div>
    </footer>}
    {compact && track && <NowPlayingCards state={view} command={transport} canSing={canSing} onExpandLyrics={() => select("lyrics")} />}
    </main>
    </div>
    {lyricsFullScreen && <LyricsOverlay state={shown} command={act} canSing={canSing} close={() => { setStage(false); if (compact) select("queue"); }} controls={<>
      <SeekControl key={track?.queueId ?? track?.id} state={view} ready={mirror ? true : ready} command={transport} previewMs={mirror?.scrubMs ?? account?.scrubMs} onPreview={preview} />
      <PlaybackControls state={view} ready={mirror ? true : ready} command={transport} />
    </>} />}
  </div>;
}
