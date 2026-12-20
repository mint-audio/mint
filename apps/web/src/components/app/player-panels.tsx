"use client";

import { memo, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { ChevronDown, Languages, Maximize2, Share, Sparkles, Undo2, X } from "lucide-react";
import { Switch } from "@/components/ui/interactive";
import { getAutoplay, getRecommended, setAutoplay, subscribeAutoplay, subscribeSmartShuffle } from "@/lib/shuffle-mode";
import { SING_VOICE, type PlayerCommand, type PlayerState } from "@/lib/player-protocol";
import { lyricsAttribution, lyricLines, lyricsSchema, lyricsUnder, sungLine, sungWord, translatedLines, translationPath, underLine, underState, type LyricLine, type Lyrics, type LyricsAttribution } from "@/lib/lyrics";
import { jamBridge, useJamBadge } from "@/lib/jam-bridge";
import { openingItems } from "@/browser/features/actions";
import { useFeatures } from "@/browser/features/api";
import { useVoice } from "@/browser/features/api";
import { FeatureGlyph } from "@/browser/features/icons";
import { overlayOpen } from "@/lib/shortcuts";
import { Artwork, ArtworkAtmosphere } from "../artwork";
import { ArtistLink } from "./music-links";
import { MusicItem } from "./music-item";
import { LyricCardDialog } from "./lyric-card-dialog";
import { TrackMenuButton, usePlayer, type SteadyState, type TrackMenuOptions } from "./player";
import { useReorder } from "./reorder";
import { songKeys } from "@mint/client/reorder";
import { useAccountPlayback, useFreshDeviceQueue, type AccountPlayback } from "./account-playback";
import { isQueueCommand } from "@/lib/account-playback";
import { SaveQueueButton } from "./save-queue";
import { useToast } from "../ui/toast";
import { latin } from "@mint/client/latin";
import { creditsPath, songCredits, type SongCredit } from "@mint/client/search";
import Link from "@/browser/link";
import { createHoldGesture } from "@/lib/music-gestures";

/** `flush` lets content such as lyrics own its padding, background and scrolling. */
export function PlayerPanel({ title, close, children, flush = false }: { title: string; close: () => void; children: React.ReactNode; flush?: boolean }) {
  const ref = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    ref.current?.focus();
    const escape = (event: KeyboardEvent) => { if (event.key === "Escape" && !event.defaultPrevented && !overlayOpen()) close(); };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [close]);
  return <aside aria-label={title} className="player-panel absolute inset-y-0 right-0 z-30 flex w-full flex-col border-l border-line bg-surface sm:w-[26rem]">
    <div className="flex items-center justify-between border-b border-line px-5 py-3"><h2 className="text-xl font-bold">{title}</h2>
      <button ref={ref} aria-label={`Close ${title.toLowerCase()}`} onClick={close} className="rounded-full p-2.5 hover:bg-hover"><X className="size-5" /></button></div>
    <div className={flush ? "flex min-h-0 flex-1 flex-col" : "min-h-0 flex-1 overflow-y-auto p-5 scrollbar-thin"}>{children}</div>
  </aside>;
}

/** The queue that is playing: this tab's, or the other device's while that one plays. */
export function PlayerQueue({ state, command, shown = true }: { state: PlayerState; command: (command: PlayerCommand) => void; shown?: boolean }) {
  const player = usePlayer(), here = player?.command ?? command;
  // Rows of another device's queue act on that queue from their menu too; anything else there works as everywhere.
  const account = useAccountPlayback(), jam = useJamBadge();
  // A Jam shows its own queue, whatever another device plays.
  const mirror = account && !account.here && !jam.active ? account : null;
  useFreshDeviceQueue(mirror, shown);
  return mirror ? <QueueContents state={mirror.state} command={mirror.control} remote={mirror}
    menuOptions={{ command: (asked) => isQueueCommand(asked) ? mirror.control(asked) : here(asked) }} />
    // Who may change a song of a Jam is looked up while drawing, so there it keeps drawing.
    : <QueueContents state={jam.active ? state : player?.state ?? state} command={here} />;
}

export const QueueContents = memo(function QueueContents({ state, command, remote, menuOptions }: {
  state: SteadyState; command: (command: PlayerCommand) => unknown; remote?: AccountPlayback; menuOptions?: TrackMenuOptions;
}) {
  const { showToast } = useToast();
  const picks = useSyncExternalStore(subscribeSmartShuffle, getRecommended, getRecommended);
  const autoplay = useSyncExternalStore(subscribeAutoplay, getAutoplay, () => true), jam = useJamBadge();
  const player = usePlayer();
  const current = state.queue.findIndex((track) => track.queueId === state.track?.queueId);
  const upcoming = current >= 0 ? state.queue.slice(current + 1) : state.queue;
  const remaining = current >= 0 ? Math.max(0, state.queueTotal - state.queueOffset - current - 1) : state.queueTotal;
  // Another device's rows are named by their place, which changes with every move, so there the song itself is the key.
  const keys = remote ? songKeys(upcoming.map((track) => track.id)) : upcoming.map((track) => track.queueId!);
  const places = new Map(upcoming.map((track, index) => [keys[index]!, track]));
  const { order, handle } = useReorder(keys, (key, { neighbor, after }) =>
    command({ action: "move", queueId: places.get(key)!.queueId!, before: places.get(neighbor)!.queueId!, after }));
  const openings = openingItems(useFeatures(), "queue", { kind: "queue", title: "Queue", songs: state.queue.slice(0, 500).map((track) => track.id) });
  const clear = () => void Promise.resolve(command({ action: "clear" })).then((done) => {
    // Another device has nothing to bring back its songs with.
    if (done !== false && !remote) showToast("Queue cleared", "neutral", { label: "Undo", onAction: () => { void command({ action: "restore" }); } });
  });
  return <div>
    {state.track && <div className="mb-6">
      <div className="mb-2 flex min-h-11 items-center justify-between gap-3">
        <h3 className="min-w-0 truncate text-sm font-semibold text-muted">{remote ? <span className="text-mint">{state.playing ? "Playing" : "Paused"} on {remote.deviceName}</span> : "Now playing"}</h3>
        {player && !remote && state.queueTotal > 1 && <SaveQueueButton source={player.queueSource} />}
      </div>
      <div className="flex items-center gap-3">
        <Artwork track={{ artworkUrl: state.track.thumb ?? "" }} className="size-12" />
        <div className="min-w-0 flex-1"><p className="truncate font-semibold text-mint">{picks.has(state.track.id) && <Sparkles aria-label="Added by smart shuffle" className="mr-1.5 inline size-3.5" />}{state.track.title}</p><p className="truncate text-sm text-muted"><ArtistLink item={state.track} /></p></div>
        <TrackMenuButton item={state.track} />
      </div>
    </div>}
    {/* A Jam or another device keeps its own queue. */}
    {!jam.active && state.dsp && <div className="mb-3 flex items-center justify-between gap-3">
      <div className="min-w-0"><p className="text-sm font-semibold">Autoplay</p><p className="text-xs text-muted">Similar songs keep playing</p></div>
      <Switch label="Autoplay" checked={autoplay} onCheckedChange={setAutoplay} />
    </div>}
    {!jam.active && !remote && state.earlier && <button onClick={() => void command({ action: "back" })} className="mb-3 flex w-full min-w-0 items-center gap-3 rounded-xl p-2 text-left hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">
      <Artwork track={{ artworkUrl: state.earlier.thumb ?? "" }} className="size-10 shrink-0" />
      <span className="min-w-0 flex-1"><span className="block text-sm font-semibold">Back to your last queue</span><span className="block truncate text-xs text-muted">{state.earlier.title}</span></span>
      <Undo2 className="mr-1 size-4 shrink-0 text-muted" aria-hidden />
    </button>}
    <div className="mb-3 flex items-center justify-between gap-3">
      <h3 className="text-sm font-bold">Next in queue{(!remote || remote.queueStatus === "ready" || upcoming.length > 0) && <span className="ml-1 font-normal text-muted tabular"> · {remaining} {remaining === 1 ? "song" : "songs"}</span>}</h3>
      <div className="flex shrink-0">
        {remaining > 1 && !remote && !jam.active && state.dsp && openings.map(({ key, label, onSelect }) => <button key={key} disabled={player?.busy} onClick={onSelect} className="min-h-11 rounded-full px-3 text-xs text-muted hover:bg-hover hover:text-fg disabled:opacity-40">{label}</button>)}
        {remaining > 0 && jam.canControl && <button onClick={clear} className="min-h-11 rounded-full px-3 text-xs text-muted hover:bg-hover hover:text-fg">Clear upcoming</button>}
      </div>
    </div>
    {remaining > upcoming.length && <p className="mb-3 text-xs text-muted">Showing the next {upcoming.length} of {remaining} songs.</p>}
    <ol className="space-y-1">
      {order.map((key) => [key, places.get(key)!] as const).map(([key, track]) => <MusicItem as="li" item={track} key={key} menuOptions={menuOptions} className="group flex flex-wrap items-center gap-1 rounded-md border-b border-line/50 pb-2 hover:bg-hover sm:flex-nowrap sm:border-0 sm:pb-0">
        <div className="flex w-full min-w-0 items-center gap-3 p-2 sm:flex-1">
          <Artwork track={{ artworkUrl: track.thumb ?? "" }} className="size-10 shrink-0" />
          <div className="min-w-0 flex-1">
            <button onClick={() => command({ action: "skip", queueId: track.queueId! })} className="block min-h-11 max-w-full truncate text-left text-sm font-semibold hover:underline" aria-label={`Play ${track.title}`}>{picks.has(track.id) && <Sparkles aria-label="Added by smart shuffle" className="mr-1.5 inline size-3.5 text-mint" />}{track.title}</button>
            <p className="truncate text-xs text-muted"><ArtistLink item={track} /></p>
          </div>
        </div>
        <span className="flex-1 sm:hidden" />
        <TrackMenuButton item={track} options={menuOptions} />
        {jamBridge.mayEdit(track.queueId!, state) && <>
        <button aria-label={`Remove ${track.title} from queue`} onClick={() => command({ action: "remove", queueId: track.queueId! })} className="grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-elevated hover:text-fg"><X className="size-4" /></button>
        {upcoming.length > 1 && handle(key, track.title)}
        </>}
      </MusicItem>)}
    </ol>
    {remote?.queueStatus === "failed" ? <p role="status" className="py-6 text-sm leading-relaxed text-muted">Can’t reach the queue on {remote.deviceName}. Trying again…</p>
      : remote?.queueStatus === "loading" ? <p role="status" className="py-6 text-sm text-muted">Loading the queue…</p>
      : !upcoming.length && <p className="py-6 text-sm leading-relaxed text-muted">{remaining > 0 ? "More songs are in your queue." : state.track ? "Your queue is empty. Add songs to play next." : "Play a song or album to start your queue."}</p>}
  </div>;
});


const compactQuery = "(max-width: 1259px)";
const subscribeCompact = (listener: () => void) => {
  const query = matchMedia(compactQuery);
  query.addEventListener("change", listener);
  return () => query.removeEventListener("change", listener);
};
const wideQuery = "(min-width: 1260px)";
const subscribeWide = (listener: () => void) => {
  const query = matchMedia(wideQuery);
  query.addEventListener("change", listener);
  return () => query.removeEventListener("change", listener);
};
/** Desktop keeps lyrics and queue beside the song instead of behind a toggle. */
export function useWideViewport() {
  return useSyncExternalStore(subscribeWide, () => matchMedia(wideQuery).matches, () => false);
}

/** Phones get full-screen lyrics; wider screens keep them in a panel or tab. */
export function useCompactViewport() {
  return useSyncExternalStore(subscribeCompact, () => matchMedia(compactQuery).matches, () => false);
}

/** How long lyrics stay where the listener scrolled before following the song again. */
export const LYRICS_RESUME_MS = 4000;
const scrollKeys = new Set(["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "]);

const toolButton = "grid size-11 shrink-0 place-items-center rounded-full bg-white/15 text-white transition-[background-color,transform] hover:bg-white/25 active:scale-95 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white";
const toolOn = "aria-pressed:bg-white aria-pressed:text-black";

/** The song waits here while its singer is taken apart: two colours, mixed, that part and meet again. */
function SingWait({ go }: { go: () => void }) {
  return <div role="status" className="sing-wait m-auto flex flex-col items-center px-6 text-center text-white">
    <div aria-hidden className="sing-bars">{Array.from({ length: 12 }, (_, i) => <span key={i} style={{ "--from": i, "--to": i % 2 ? 7 + (i - 1) / 2 : i / 2 - 1 } as React.CSSProperties}>
      <i data-voice={i % 2 ? undefined : ""} style={{ animationDelay: `${-((i * 370) % 900)}ms` }} /></span>)}</div>
    <p className="mt-8 text-2xl font-bold tracking-tight">Separating the singer…</p>
    <p className="mt-1 text-sm font-semibold text-white/70">Your song carries on when it’s ready to sing.</p>
    <button type="button" onClick={go} className="mt-6 min-h-11 rounded-full bg-white/15 px-5 text-sm font-bold transition-[background-color,transform] hover:bg-white/25 active:scale-95 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white">Play without waiting</button>
  </div>;
}

/** Sing: big lyrics with the singer turned down by as much as the slider says. */
function SingBar({ state, command, onSing, canSing, note, children }: {
  state: PlayerState; command: (command: PlayerCommand) => void; onSing?: () => void; canSing: boolean; note?: React.ReactNode; children?: React.ReactNode;
}) {
  const offer = useVoice(), voice = canSing ? state.sing : undefined, on = voice !== undefined;
  const supported = typeof AudioWorkletNode !== "undefined" || state.singCopy !== undefined;
  return <div className="relative flex shrink-0 flex-wrap items-center gap-2 px-6 pb-4 pt-2 sm:px-8">
    {canSing && offer && <button type="button" aria-pressed={on} onClick={() => { command({ action: "sing", value: on ? null : SING_VOICE }); if (!on) onSing?.(); }}
      className={`inline-flex h-11 shrink-0 items-center gap-2 rounded-full px-5 text-sm font-bold transition-[background-color,transform] active:scale-95 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white ${on ? "bg-mint text-mint-ink hover:bg-mint-strong" : "bg-white/15 text-white hover:bg-white/25"}`}>
      <FeatureGlyph icon={offer.icon} className="size-4" />{offer.name}
    </button>}
    <div className="ml-auto flex items-center gap-2">{children}
      {on && onSing && <button type="button" onClick={onSing} aria-label="Sing full screen" className={`${toolButton} hidden min-[1260px]:grid`}><Maximize2 className="size-4" aria-hidden /></button>}
    </div>
    {note}
    {on && <div className="order-last w-full text-xs font-semibold text-white/80">
      {supported ? <label className="block max-w-md"><span className="flex justify-between"><span>Voice</span><span className="tabular">{voice}%</span></span>
        <input aria-label="Voice" aria-valuetext={`${voice}%`} type="range" min="0" max="100" value={voice} style={{ "--seek-progress": `${voice}%` } as React.CSSProperties}
          onChange={(event) => command({ action: "sing", value: Number(event.target.value) })} className="player-seek player-volume block h-6 w-full accent-mint" />
        <span className="block font-normal text-white/60">{state.singCopy === "ready" ? "Only the singer gets quieter." : state.singCopy === "waiting" ? "Getting this song ready to sing." : state.singCopy === "working" ? "Separating the singer. It gets clearer in a moment." : "Turns the singer down. Some songs keep a little voice."}</span></label>
        : <p className="font-normal">This browser can’t turn the singer down.</p>}
    </div>}
  </div>;
}

/** Keeps the screen on while someone sings along. */
function useScreenAwake(on: boolean) {
  useEffect(() => {
    if (!on || !("wakeLock" in navigator)) return;
    let lock: WakeLockSentinel | undefined, done = false;
    const ask = () => {
      if (document.visibilityState !== "visible") return;
      void navigator.wakeLock.request("screen").then((next) => { if (done) void next.release(); else lock = next; }, () => undefined);
    };
    ask();
    // The browser lets go whenever the tab is hidden.
    document.addEventListener("visibilitychange", ask);
    return () => { done = true; document.removeEventListener("visibilitychange", ask); void lock?.release(); };
  }, [on]);
}

/** `onSing` runs when Sing is switched on; without `canSing` the song isn't playing here, so there is no voice to lower. */
export function LyricsPanel({ state, command, before, after, className, canSing = true, onSing }: {
  state: PlayerState; command: (command: PlayerCommand) => void; before?: React.ReactNode; after?: React.ReactNode; className?: string;
  canSing?: boolean; onSing?: () => void;
}) {
  canSing = useVoice() !== null && canSing;
  const track = state.track, id = track?.id;
  const song = useLyrics(id);
  // With its song, which may end while the card is open.
  const [sharing, setSharing] = useState<{ line: string; track: NonNullable<PlayerState["track"]> } | null>(null);
  const share = (line: string) => { if (track) setSharing({ line, track }); };
  const { timed, lines } = useMemo(() => lyricLines(song.result?.lyrics), [song.result]);
  // The line being sung, or the first one when there is no time to go by.
  const line = (timed ? lines.findLast((line) => line.text && line.time + song.result!.offsetMs <= state.time) : undefined)?.text ?? lines.find((line) => line.text)?.text;
  const below = useUnder(id, song.result?.translate ?? false, lines);
  return <div className={`lyrics-stage ${className ?? ""}`}>
    <ArtworkAtmosphere src={state.track?.thumb} />
    {before}
    {id && canSing && state.singCopy === "waiting" ? <SingWait go={() => command({ action: "resume" })} /> : id ? <TrackLyrics key={id} {...song} id={id} onHold={share} under={below.under} time={state.time} playing={state.playing && !state.loading} big={canSing && state.sing !== undefined} command={command} />
      : <p className="m-auto px-6 text-center text-base font-bold text-white/70">Choose a song to see its lyrics.</p>}
    {id && (canSing || line) && <SingBar state={state} command={command} onSing={onSing} canSing={canSing} note={below.note && <p role="status" className="w-full text-right text-xs font-semibold text-white/75">{below.note}{" "}
      {below.retry && <button type="button" onClick={below.retry} className="min-h-8 rounded underline underline-offset-2 hover:text-white">Try again</button>}</p>}>
      {below.canLatin && <button type="button" aria-label="Latin letters" title="Latin letters" aria-pressed={below.choice === "latin"} onClick={() => lyricsUnder.toggle("latin")}
        className={`${toolButton} text-sm font-bold ${toolOn}`}>Abc</button>}
      {below.canTranslate && <button type="button" aria-label="Translate" title="Translate" aria-pressed={below.choice === "translation"} onClick={() => lyricsUnder.toggle("translation")}
        className={`${toolButton} ${toolOn}`}><Languages className="size-4" aria-hidden /></button>}
      {line && <button type="button" aria-label="Share this lyric" title="Share this lyric" onClick={() => share(line)} className={toolButton}><Share className="size-4" aria-hidden /></button>}
    </SingBar>}
    {after}
    {sharing && <LyricCardDialog {...sharing} close={() => setSharing(null)} />}
  </div>;
}

type LyricsResult = { lyrics: Lyrics | null; offsetMs: number; translate: boolean; attribution: LyricsAttribution | null };

interface LyricsLoad { result: LyricsResult | null; error: string | null; retryRemaining: number; retry: () => void }

function useLyrics(id?: string): LyricsLoad {
  const [loaded, setLoaded] = useState<{ id?: string; result: LyricsResult | null; error: string | null }>({ result: null, error: null });
  const [attempt, setAttempt] = useState(0);
  const [retryRemaining, setRetryRemaining] = useState(0);
  useEffect(() => {
    if (!id) return;
    const controller = new AbortController();
    void fetch(`/api/player/lyrics/${id}`, { signal: controller.signal, cache: "no-store" }).then(async (response) => {
      const body = await response.json().catch(() => ({}));
      if (!response.ok) {
        setRetryRemaining(Number(response.headers.get("retry-after")) || 5);
        throw new Error(body.error ?? "Lyrics could not load.");
      }
      if (!controller.signal.aborted) setLoaded({ id, error: null, result: { lyrics: body.lyrics === null ? null : lyricsSchema.parse(body.lyrics),
        offsetMs: Number(body.offsetMs) || 0, translate: body.translate === true, attribution: lyricsAttribution(body) } });
    }).catch((error: unknown) => { if (!controller.signal.aborted) setLoaded({ id, result: null, error: error instanceof Error ? error.message : "Lyrics could not load." }); });
    return () => controller.abort();
  }, [id, attempt]);
  useEffect(() => {
    if (retryRemaining <= 0) return;
    const timer = setTimeout(() => setRetryRemaining((seconds) => Math.max(0, seconds - 1)), 1000);
    return () => clearTimeout(timer);
  }, [retryRemaining]);
  const current = loaded.id === id ? loaded : { result: null, error: null };
  return { result: current.result, error: current.error, retryRemaining,
    retry: () => { setLoaded({ result: null, error: null }); setAttempt((n) => n + 1); } };
}

/** Translation or Latin letters below the lines, and whether this song can have them. */
function useUnder(id: string | undefined, canTranslate: boolean, lines: LyricLine[]) {
  const wanted = useSyncExternalStore(lyricsUnder.subscribe, lyricsUnder.get, () => null);
  const canLatin = useMemo(() => lines.some((line) => latin(line.text)), [lines]);
  const [loaded, setLoaded] = useState<{ id?: string; words?: Map<string, string> }>({});
  const [attempt, setAttempt] = useState(0);
  const done = loaded.id !== undefined && loaded.id === id, words = done ? loaded.words : undefined;
  const { choice, failed, note } = underState(wanted, canTranslate, canLatin, done, words);
  const translating = choice === "translation";
  useEffect(() => {
    if (!id || !translating) return;
    const controller = new AbortController();
    void fetch(translationPath(id, navigator.language), { signal: controller.signal, cache: "no-store" }).then(async (response) => {
      if (!response.ok) throw new Error();
      setLoaded({ id, words: translatedLines(await response.json()) });
    }).catch(() => { if (!controller.signal.aborted) setLoaded({ id }); });
    return () => { controller.abort(); setLoaded({}); };
  }, [id, translating, attempt]);
  return { canLatin, canTranslate, choice, note,
    under: useMemo(() => (text: string) => underLine(choice, text, words), [choice, words]),
    retry: failed ? () => { setLoaded({}); setAttempt((n) => n + 1); } : undefined };
}

/**
 * The line being sung, and the time as far as it is known. Players report their time only a few times a second,
 * so this moves on to a line that starts before the next report right when it starts.
 */
function useSungLine(lines: LyricLine[], time: number, running: boolean) {
  const { index, next } = useMemo(() => sungLine(lines, time), [lines, time]);
  const [early, setEarly] = useState<{ time: number; next: number }>();
  useEffect(() => {
    if (!running || next === undefined || next - time > 600) return;
    const timer = setTimeout(() => setEarly({ time, next }), next - time);
    return () => clearTimeout(timer);
  }, [next, time, running]);
  return early?.time === time && early.next === next ? { index: sungLine(lines, early.next).index, time: early.next } : { index, time };
}

type Under = (text: string) => string | undefined;

function TrackLyrics({ id, under, result, error, retryRemaining, retry, time, playing, big, command, onHold }: LyricsLoad & {
  id: string; time: number; playing: boolean; big: boolean; command: (command: PlayerCommand) => void; onHold: (line: string) => void; under: Under;
}) {
  const [follow, setFollow] = useState(true);
  const resumeTimer = useRef<number | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const active = useRef<HTMLButtonElement>(null);
  const lyrics = result?.lyrics ?? null;
  const offset = result?.offsetMs ?? 0;
  const { timed, lines } = useMemo(() => lyricLines(lyrics), [lyrics]);
  const { index, time: sung } = useSungLine(timed ? lines : noLines, time - offset, playing);
  useEffect(() => () => { if (resumeTimer.current !== null) clearTimeout(resumeTimer.current); }, []);
  useEffect(() => {
    const line = active.current, region = scroller.current;
    if (!follow || index < 0 || !line || !region) return;
    region.scrollTo({
      top: Math.max(0, line.offsetTop - region.clientHeight * 0.35),
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth",
    });
  }, [index, follow, big, under]);
  const pause = useCallback(() => {
    setFollow(false);
    if (resumeTimer.current !== null) clearTimeout(resumeTimer.current);
    resumeTimer.current = window.setTimeout(() => { resumeTimer.current = null; setFollow(true); }, LYRICS_RESUME_MS);
  }, []);
  const seek = useCallback((value: number) => {
    if (resumeTimer.current !== null) clearTimeout(resumeTimer.current);
    resumeTimer.current = null;
    setFollow(true);
    command({ action: "seek", value });
  }, [command]);
  return <div ref={scroller} data-player-sheet-scroll tabIndex={0} aria-label="Lyrics" className="lyrics-scroll px-6 sm:px-8"
    onWheel={pause} onTouchMove={pause} onKeyDown={(event) => { if (event.target === event.currentTarget && scrollKeys.has(event.key)) pause(); }}>
    {error ? <div role="alert" className="flex min-h-full flex-col items-center justify-center py-10 text-center">
      <p className="text-base font-bold text-white/80">{error}</p>
      <button type="button" disabled={retryRemaining > 0} className="mt-4 min-h-11 rounded-full bg-white/15 px-5 text-sm font-semibold text-white hover:bg-white/25 disabled:cursor-not-allowed disabled:opacity-50"
        onClick={retry}>{retryRemaining > 0 ? `Retry in ${retryRemaining}s` : "Retry lyrics"}</button>
    </div> : !result ? <LyricsSkeleton />
      : <LyricsBody lyrics={lyrics} attribution={result.attribution} offsetMs={offset} time={sung + offset} playing={playing} big={big} index={index} activeRef={active} onSeek={seek} onHold={onHold} under={under} />}
    {/* The space lets the last line rise to where the sung one sits. */}
    {(result || error) && <div className={lyrics ? "pb-[30vh]" : undefined}><SongCredits id={id} /></div>}
  </div>;
}

function LyricsSkeleton() {
  return <div role="status" className="space-y-5 py-10">
    <span className="sr-only">Loading lyrics</span>
    {["w-4/5", "w-3/5", "w-11/12", "w-2/3", "w-3/4", "w-1/2"].map((width) => <div key={width} aria-hidden className={`h-7 animate-pulse rounded-md bg-white/10 ${width}`} />)}
  </div>;
}

const noLines: LyricLine[] = [];
const lineText = "text-2xl font-extrabold leading-[1.2] tracking-tight @sm:text-3xl @2xl:text-4xl";
const bigText = "text-[2.25rem] font-extrabold leading-[1.15] tracking-tight @2xl:text-6xl";

/** Words fill as they are sung. The player reports its time only a few times a second, so this counts on between reports. */
function SungWords({ line, end, time, playing }: { line: LyricLine; end: number; time: number; playing: boolean }) {
  const [now, setNow] = useState(time);
  useEffect(() => {
    if (!playing) return;
    const started = performance.now();
    let frame = requestAnimationFrame(function tick(at) {
      setNow(time + Math.min(500, Math.max(0, at - started)));
      frame = requestAnimationFrame(tick);
    });
    return () => cancelAnimationFrame(frame);
  }, [time, playing]);
  const words = line.words!, { index, part } = sungWord(words, end, playing ? Math.max(now, time) : time);
  return words.map((word, i) => <span key={i} className={i < index ? undefined : i > index ? "text-white/45" : "bg-clip-text text-transparent"}
    style={i === index ? { backgroundImage: `linear-gradient(90deg, #fff ${part * 100}%, rgb(255 255 255 / .45) ${part * 100}%)` } : undefined}>{word.text}</span>);
}

/** Spotify-style lyrics: sung lines dimmed, the current line bright, upcoming lines muted; provider credit last. */
export function LyricsBody({ lyrics, attribution, offsetMs, time, playing = false, big = false, index, activeRef, onSeek, onHold, under }: {
  lyrics: Lyrics | null; attribution: LyricsAttribution | null; offsetMs: number; time: number; playing?: boolean; big?: boolean; index: number;
  activeRef?: React.Ref<HTMLButtonElement>; onSeek: (milliseconds: number) => void; onHold: (line: string) => void; under: Under;
}) {
  const { timed, lines } = useMemo(() => lyricLines(lyrics), [lyrics]);
  const [gesture] = useState(createHoldGesture);
  useEffect(() => () => gesture.cancel(), [gesture]);
  const size = big ? bigText : lineText;
  if (!lyrics || (!lyrics.instrumental && !lines.length)) {
    return <p role="status" className="flex min-h-[80%] items-center justify-center py-10 text-center text-lg font-bold text-white/70">No lyrics for this song</p>;
  }
  if (lyrics.instrumental) return <p className="flex min-h-[80%] items-center justify-center py-10 text-center text-2xl font-extrabold text-white/80">♪ Instrumental</p>;
  /** Hold or right-click a line to share it. */
  const holdable = (text: string): React.HTMLAttributes<HTMLElement> => text ? {
    onContextMenu: (event) => {
      if (getSelection()?.toString()) return;
      event.preventDefault(); gesture.cancel();
      if (!gesture.held) onHold(text);
    },
    onPointerDown: (event) => {
      gesture.reset();
      if (event.pointerType !== "mouse" && event.isPrimary) gesture.start({ x: event.clientX, y: event.clientY }, () => onHold(text));
    },
    onPointerMove: (event) => gesture.move({ x: event.clientX, y: event.clientY }),
    onPointerUp: gesture.cancel, onPointerCancel: gesture.cancel,
    onClickCapture: (event) => { if (gesture.consumeClick()) { event.preventDefault(); event.stopPropagation(); } },
  } : {};
  const below = (text: string) => { const words = under(text); return words && <span className="mt-1 block text-[0.62em] font-semibold leading-snug tracking-normal opacity-80">{words}</span>; };
  return <div className="pt-8">
    {timed ? <ol className={`flex flex-col ${big ? "gap-7" : "gap-4"}`}>{lines.map((line, i) => {
      const at = Math.max(0, line.time + offsetMs);
      const tone = i === index ? "text-white" : i < index ? "text-white/65" : "text-white/40";
      return <li key={`${line.time}-${i}`}><button type="button" ref={i === index ? activeRef : undefined} aria-current={i === index ? "true" : undefined}
        aria-label={`Seek to ${Math.floor(at / 1000)} seconds: ${line.text || "Instrumental break"}${under(line.text) ? `. ${under(line.text)}` : ""}`} onClick={() => onSeek(at)} {...holdable(line.text)}
        className={`lyrics-line block min-h-11 w-full rounded-md py-1 text-left transition-colors duration-300 hover:text-white ${size} ${tone}`}>
        {i === index && line.words?.length ? <SungWords line={line} end={lines[i + 1]?.time ?? Infinity} time={time - offsetMs} playing={playing} /> : line.text || "♪"}
        {below(line.text)}
      </button></li>;
    })}</ol> : <div className="flex flex-col gap-4">{lines.map(({ text }, i) => <p key={i} {...holdable(text)} className={`lyrics-line ${size} text-white ${text ? "" : "h-4"}`}>{text}{below(text)}</p>)}</div>}
    <LyricsCredit source={attribution?.source ?? lyrics.source} attribution={attribution} />
  </div>;
}

function LyricsCredit({ source, attribution }: { source: string; attribution: LyricsAttribution | null }) {
  return <footer className="mt-14 text-[11px] leading-relaxed text-white/55">
    <p>Lyrics provided by {source}</p>
    {attribution?.copyright && <p>{attribution.copyright}</p>}
    {attribution?.trackingUrl && <img src={attribution.trackingUrl} alt="" width={1} height={1} referrerPolicy="no-referrer" className="absolute h-px w-px opacity-0" />}
  </footer>;
}

/** Who made the song, below its lyrics; nothing when nobody is known. A name searches for more from them. */
function SongCredits({ id }: { id: string }) {
  const [credits, setCredits] = useState<SongCredit[]>([]);
  useEffect(() => {
    const controller = new AbortController();
    void fetch(creditsPath(id), { signal: controller.signal }).then(async (response) => { if (response.ok) setCredits(songCredits(await response.json())); }).catch(() => undefined);
    return () => controller.abort();
  }, [id]);
  if (!credits.length) return null;
  return <section aria-label="Credits" className="pb-10 pt-8">
    <h3 className="mb-3 text-lg font-bold text-white">Credits</h3>
    <dl className="space-y-3 text-sm">{credits.map(({ role, names }) => <div key={role}>
      <dt className="text-white/65">{role}</dt>
      <dd className="font-semibold text-white">{names.map((name, i) => <span key={name}>{i > 0 && ", "}<Link href={`/app/search?q=${encodeURIComponent(name)}`} className="rounded hover:underline focus-visible:outline-2 focus-visible:outline-white">{name}</Link></span>)}</dd>
    </div>)}</dl>
  </section>;
}

/** Full-screen lyrics for phones and for Sing, like a music app's lyrics card; Back and Escape close it. */
export function LyricsOverlay({ state, command, controls, close, canSing = true }: {
  state: PlayerState; command: (command: PlayerCommand) => void; controls: React.ReactNode; close: () => void; canSing?: boolean;
}) {
  canSing = useVoice() !== null && canSing;
  useScreenAwake(state.sing !== undefined && (state.playing || state.singCopy === "waiting"));
  const dialog = useRef<HTMLDialogElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);
  const closeLatest = useRef(close);
  useEffect(() => { closeLatest.current = close; });
  useEffect(() => {
    const element = dialog.current;
    if (!element) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!element.open) element.showModal();
    closeButton.current?.focus();
    window.history.pushState({ ...(window.history.state ?? {}), mintLyrics: true }, "");
    const back = () => { if (!window.history.state?.mintLyrics) closeLatest.current(); };
    window.addEventListener("popstate", back);
    return () => {
      window.removeEventListener("popstate", back);
      if (element.open) element.close();
      if (previous?.isConnected) previous.focus({ preventScroll: true });
    };
  }, []);
  const dismiss = () => {
    if (window.history.state?.mintLyrics) window.history.back();
    else closeLatest.current();
  };
  return <dialog ref={dialog} aria-label="Lyrics" className="lyrics-overlay"
    onCancel={(event) => {
      // React passes on the same event from a dialog opened on top of this one.
      if (event.target !== event.currentTarget) return;
      event.preventDefault(); dismiss();
    }}
    onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); dismiss(); } }}
    onPointerDown={(event) => event.stopPropagation()}>
    <LyricsPanel state={state} command={command} canSing={canSing} className="h-full"
      before={<header className="relative flex shrink-0 items-center gap-2 px-2 pb-1 pt-2">
        <button ref={closeButton} type="button" aria-label="Close lyrics" onClick={dismiss} className="grid size-11 shrink-0 place-items-center rounded-full text-white hover:bg-white/10"><ChevronDown className="size-6" /></button>
      </header>}
      after={<footer aria-label="Lyrics playback controls" className="relative shrink-0 px-4 pb-3 pt-2">{controls}</footer>} />
  </dialog>;
}
