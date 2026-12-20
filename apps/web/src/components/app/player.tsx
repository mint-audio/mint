"use client";

import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import { createPortal } from "react-dom";
import { usePathname, useRouter, useSearchParams } from "@/browser/navigation";
import Link from "@/browser/link";
import { ListMusic, Mic2, MoreHorizontal, Volume2, VolumeX, X } from "lucide-react";
import { openReportIssue } from "./report-issue";
import { useToast } from "@/components/ui/toast";
import type { QueueSource } from "./save-queue";
import { PlayerDevices } from "./player-devices";
import { JamButton } from "./jam-button";
import { health } from "@/browser/health";
import { apps } from "@/browser/features/apps";
import { Companions } from "@/browser/features/companion";
import { AppFrames } from "@/browser/features/app-frames";
import { useFeatures } from "@/browser/features/api";
import { useImports } from "@/browser/imports";
import { itemCollection } from "@/lib/browser-catalog";
import { jamBridge, useJamBadge } from "@/lib/jam-bridge";
import { Artwork } from "@/components/artwork";
import { getSaveHistory, getSound, soundFormat } from "@/lib/shuffle-mode";
import { playerItemSchema, type PlayerCommand, type PlayerItem, type PlayerState } from "@/lib/player-protocol";
import { playerAnalysisSchema } from "@/lib/player-analysis";
import { createOutage, unanswered } from "@/lib/outage";
import { getLocalDeviceId, startDeviceBridge } from "@/lib/device-client";
import { attachCast, useCast } from "@/lib/cast";
import { endsAlong, followAlong, playAlong, stopPlayingAlong } from "@/lib/play-along";
import { randomId } from "@/lib/id";
import { shareItem } from "@/lib/share-link";
import { type Origin, canFollow, canRadio } from "@mint/client/plugins";
import type { Also } from "@mint/client/plugin-links";
import { albumPath, artistPath, songPath } from "@mint/client/links";
import { ListeningHistory } from "@/lib/listening-history";
import { TrackMusicActions } from "./track-music-actions";
import { catalogArtistId, useAdminActions, useBrowserActions, type RadioSeed } from "@/lib/browser-actions";
import { useDescribedArtist } from "@/lib/described-artist";
import { LikeButton } from "./like-button";
import { likeableTrack } from "./likes-store";
import { openVersions, useVersionsOffered, VersionsHost } from "@/browser/song-versions";
import { albumRef } from "@mint/client/versions";
import { useVoice } from "@/browser/features/api";
import { FeatureActions, openingItems } from "@/browser/features/actions";
import { PlaylistPickerHost } from "./playlist-picker";
import { singCopy, type SingCopy } from "@mint/client/sing";
import { NativePlayer, playbackMessage } from "@/lib/native-player";
import { HostProvider } from "./host/host-provider";
import { HostButton, HostSheets } from "./host/host-ui";
import { PeekInsideHost, openPeek } from "./peek-inside";
import { LyricsOverlay, LyricsPanel, PlayerPanel, PlayerQueue, useCompactViewport } from "./player-panels";
import { overlayOpen } from "@/lib/shortcuts";
import { toggleMute, usePlayerKeys } from "./player-keys";
import { PlaybackControls, SeekControl, tabTitle, Transport } from "./player-controls";
import { NowPlaying } from "./now-playing";
import { SleepTimerHost, sleepMenu } from "./sleep-timer";
import { AccountPlaybackProvider, useAccountPlayback, type AccountPlayback } from "./account-playback";
import { deviceQueueEntry } from "@mint/client/device-queue";
import { ArtistLink } from "./music-links";
import { MusicItem } from "./music-item";
import { playerSheetArtworkOrigin, playerSheetDestination, playerSheetProgress, playerSheetReleaseVelocity, stepPlayerSheetSpring } from "./player-sheet-gesture";

/**
 * Extra context for songs that aren't library tracks yet (catalog search, artist and album pages): queue,
 * like and playlist actions add the song first, and navigation goes to its catalog pages.
 */
export type TrackMenuOptions = {
  /** Resolves the playable library item, adding the song when needed. */
  resolve?: () => Promise<PlayerItem>;
  /** Resolves the library track ID as soon as the song is in the library (it may still be importing). */
  trackId?: () => Promise<string>;
  /** Stable key for liking the song before it reaches the library. */
  likeKey?: string;
  /** Takes the menu's player commands for a song listed from another device's queue. */
  command?: (command: PlayerCommand) => unknown;
  artistHref?: string;
  albumHref?: string;
  /** The album page it is listed on, when the song itself doesn't say. */
  albumId?: string | null;
  /** Where a song not in the library yet can be found. */
  shareHref?: string;
  /** Where a song not in the library yet comes from; songs in it know that themselves. */
  origin?: Origin | null;
  /** Other sources that have a song not in the library yet. */
  also?: readonly Also[];
  /** Context-specific actions shown after the shared song actions, e.g. "Remove from this playlist". */
  extraActions?: { label: string; onSelect: () => void; danger?: boolean }[];
};
type Menu = { item: PlayerItem; x: number; y: number; path: string; returnTo: HTMLElement | null; options?: TrackMenuOptions };
type SheetGesture = {
  pointerId: number;
  startX: number;
  startY: number;
  startProgress: number;
  travel: number;
  origin: HTMLElement;
  captureTarget: HTMLElement;
  scrollCollapse: boolean;
  active: boolean;
  samples: { y: number; time: number }[];
};
/** All but the position, which changes several times a second. */
export type SteadyState = Omit<PlayerState, "time">;
interface PlayerContext {
  ready: boolean;
  busy: boolean;
  state: SteadyState;
  /** Acts on this tab's player; Autoplay, radio and the DJ fill its queue this way. */
  command: (command: PlayerCommand) => Promise<boolean>;
  /** Adds what the listener picked to the queue that is playing, also when that is on another device. */
  enqueue: (items: PlayerItem[], next?: boolean) => Promise<boolean>;
  /** The whole queue, not just the part in `state`. */
  queueSource: () => QueueSource;
  menu: (item: PlayerItem, point: { x: number; y: number }, returnTo?: HTMLElement | null, options?: TrackMenuOptions) => void;
}
const Context = createContext<PlayerContext | null>(null);
const Live = createContext<PlayerState | null>(null);
interface ShellContext {
  nowPlaying: boolean; ready: boolean;
  devicesEnabled: boolean;
  sheetActive: boolean;
  measureSheetArtwork: () => void;
  panel: "queue" | "lyrics" | "feature" | null; setPanel: (panel: "queue" | "lyrics" | "feature" | null) => void;
  returnTo: string; rememberReturn: () => void;
  restorePageScroll: () => void;
  expandPlayer: (opener?: HTMLElement | null) => void;
  collapsePlayer: () => void;
  onSheetPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  onSheetPointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  onSheetPointerUp: (event: ReactPointerEvent<HTMLElement>) => void;
  onSheetPointerCancel: (event: ReactPointerEvent<HTMLElement>) => void;
  onSheetLostPointerCapture: (event: ReactPointerEvent<HTMLElement>) => void;
  onSheetClickCapture: (event: ReactMouseEvent<HTMLElement>) => void;
}
const ShellContext = createContext<ShellContext | null>(null);
/** The player without its position, so what is drawn with it rests while a song plays. */
export const usePlayer = () => useContext(Context);
/** The player with its position: draws again a few times a second while a song plays. */
export function useLivePlayer() {
  const player = useContext(Context), state = useContext(Live);
  return player && state && { ...player, state };
}
/** Goes to the admin's health page only. */
const quiet = (error: unknown) => health.error(error, { where: "player" });
const empty: PlayerState = { playing: false, time: 0, duration: 0, volume: 100, shuffle: false, repeat: 0, track: null, queue: [], queueTotal: 0, queueOffset: 0 };
/** Nothing but the position changed. Every state has a new queue array with the same songs in it. */
export const samePlayer = (a: PlayerState, b: PlayerState) => (Object.keys({ ...a, ...b }) as (keyof PlayerState)[]).every((key) =>
  key === "time" || a[key] === b[key] || key === "queue" && a.queue.length === b.queue.length && a.queue.every((song, index) => song === b.queue[index]));

/** Keys that open a page: search, and the list of keys. */
export function PageShortcuts() {
  const pathname = usePathname(), router = useRouter();
  useEffect(() => {
    const keydown = (event: globalThis.KeyboardEvent) => {
      const target = event.target;
      if (target instanceof HTMLElement && (target.isContentEditable || target.matches("input:not([type=range]),textarea,select")) || event.defaultPrevented || overlayOpen()) return;
      if (event.key === "?" && !event.metaKey && !event.ctrlKey) { event.preventDefault(); router.push("/app/settings?section=about"); return; }
      const shortcut = event.key === "/" && !event.metaKey && !event.ctrlKey && !event.altKey ||
        event.key.toLowerCase() === "k" && (event.metaKey || event.ctrlKey) && !event.altKey;
      if (!shortcut) return;
      event.preventDefault();
      if (pathname === "/app/search") window.dispatchEvent(new Event("mint:focus-search"));
      else router.push("/app/search");
    };
    window.addEventListener("keydown", keydown);
    return () => window.removeEventListener("keydown", keydown);
  }, [pathname, router]);
  return null;
}

export function PlayerProvider({ children, memberId, capabilities }: {
  children: React.ReactNode;
  memberId: string;
  capabilities?: { devices?: boolean; history?: boolean; analysis?: boolean; discovery?: boolean };
}) {
  const devicesEnabled = capabilities?.devices !== false;
  const historyEnabled = capabilities?.history !== false;
  const analysisEnabled = capabilities?.analysis !== false;
  const pathname = usePathname();
  const params = useSearchParams();
  const router = useRouter();
  const nowPlaying = pathname === "/app/now-playing";
  const first = useRef<HTMLAudioElement>(null), second = useRef<HTMLAudioElement>(null);
  const engine = useRef<NativePlayer | null>(null);
  const selectionRequest = useRef<string | null>(null);
  const remote = useRef<AccountPlayback | null>(null);
  const [busy, setBusy] = useState(false);
  const [state, setState] = useState<PlayerState>(empty), [steady, setSteady] = useState<PlayerState>(empty);
  const ready = state.dsp !== undefined;
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { if (error) health.error(error, { where: "player" }); }, [error]);
  // While music plays a message has done its job; in silence it stays, as the reason why.
  useEffect(() => {
    if (!error || !state.playing) return;
    const timer = setTimeout(() => setError(null), 8000);
    return () => clearTimeout(timer);
  }, [error, state.playing]);
  const [selection, setSelection] = useState<Menu | null>(null);
  const [returnTo, setReturnTo] = useState("/app/library");
  const returnToRef = useRef(returnTo);
  const [sheetActive, setSheetActive] = useState(nowPlaying);
  const sheetProgress = useRef(0);
  const sheetFrame = useRef<number | null>(null);
  const sheetTarget = useRef(0);
  const gesture = useRef<SheetGesture | null>(null);
  const suppressClick = useRef(false);
  const suppressClickTimer = useRef<number | null>(null);
  const focusReturn = useRef<HTMLElement | null>(null);
  const pageScrollPosition = useRef(0);
  const pendingFocusRestore = useRef(false);
  const [panelSelection, setPanelSelection] = useState<{ surface: string; value: ShellContext["panel"] } | null>(null);
  const surface = `${pathname}?${params.toString()}`;
  const requestedPanel = pathname === "/app/now-playing" && ["lyrics", "queue", "feature"].includes(params.get("tab") ?? "") ? params.get("tab") as "lyrics" | "queue" | "feature" : null;
  const panel = panelSelection?.surface === surface ? panelSelection.value : requestedPanel;
  const setPanel = useCallback((value: ShellContext["panel"]) => setPanelSelection({ surface, value }), [surface]);
  const nowPlayingRef = useRef(nowPlaying);
  const restorePageScroll = useCallback(() => {
    const content = document.querySelector<HTMLElement>(".listening-content");
    if (content) content.scrollTop = pageScrollPosition.current;
  }, []);
  useEffect(() => {
    nowPlayingRef.current = nowPlaying;
    returnToRef.current = returnTo;
  }, [nowPlaying, returnTo]);
  const rememberReturn = useCallback(() => {
    const destination = `${location.pathname}${location.search}`;
    returnToRef.current = destination;
    setReturnTo(destination);
    focusReturn.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    pageScrollPosition.current = document.querySelector<HTMLElement>(".listening-content")?.scrollTop ?? 0;
    setSheetActive(true);
  }, []);

  // While the sheet moves, only the sheet and dock subtrees read the progress, so it is written there. Writing a custom property on the root restyles the whole document every frame.
  const writeSheetProgress = useCallback((progress: number) => {
    sheetProgress.current = progress;
    const root = document.documentElement;
    const surfaces = document.querySelectorAll<HTMLElement>(".player-sheet, .player-dock");
    if (progress === 0 || progress === 1) {
      root.style.setProperty("--player-progress", String(progress));
      for (const surface of surfaces) surface.style.removeProperty("--player-progress");
    } else {
      for (const surface of surfaces) surface.style.setProperty("--player-progress", String(progress));
    }
    root.toggleAttribute("data-player-sheet-moving", progress !== 1);
  }, []);

  const measureSheet = useCallback(() => {
    const dock = document.querySelector<HTMLElement>(".player-dock");
    const offset = dock ? dock.getBoundingClientRect().top : window.innerHeight;
    document.documentElement.style.setProperty("--player-collapse-offset", `${Math.max(0, offset)}px`);
  }, []);

  const measureSheetArtwork = useCallback(() => {
    measureSheet();
    const root = document.documentElement;
    const surfaces = [...document.querySelectorAll<HTMLElement>(".player-sheet, .player-dock")];
    const before = [root, ...surfaces].map((element) => element.style.getPropertyValue("--player-progress"));
    for (const element of [root, ...surfaces]) element.style.setProperty("--player-progress", "1");
    let mini: DOMRect | undefined;
    let expanded: DOMRect | undefined;
    try {
      mini = document.querySelector<HTMLElement>(".player-mini-artwork")?.getBoundingClientRect();
      expanded = document.querySelector<HTMLElement>(".player-expanded-artwork .now-playing-art")?.getBoundingClientRect();
    } finally {
      [root, ...surfaces].forEach((element, index) => {
        if (before[index]) element.style.setProperty("--player-progress", before[index]!);
        else element.style.removeProperty("--player-progress");
      });
    }

    if (!mini || !expanded) {
      root.style.setProperty("--player-art-from-x", "0px");
      root.style.setProperty("--player-art-from-y", "0px");
      root.style.setProperty("--player-art-from-scale", "1");
      return;
    }

    const collapseOffset = Number.parseFloat(root.style.getPropertyValue("--player-collapse-offset")) || 0;
    const origin = playerSheetArtworkOrigin(
      { x: mini.left, y: mini.top, width: mini.width, height: mini.height },
      { x: expanded.left, y: expanded.top, width: expanded.width, height: expanded.height },
      collapseOffset,
    );
    root.style.setProperty("--player-art-from-x", `${origin.x}px`);
    root.style.setProperty("--player-art-from-y", `${origin.y}px`);
    root.style.setProperty("--player-art-from-scale", String(origin.scale));
    root.style.setProperty("--player-art-expanded-x", `${expanded.left}px`);
    root.style.setProperty("--player-art-expanded-y", `${expanded.top}px`);
    root.style.setProperty("--player-art-expanded-width", `${expanded.width}px`);
  }, [measureSheet]);

  const finishSheet = useCallback((destination: number, navigate: boolean) => {
    sheetTarget.current = destination;
    writeSheetProgress(destination);
    if (destination === 1) {
      setSheetActive(true);
      if (navigate && !nowPlayingRef.current) router.push("/app/now-playing", { scroll: false });
      return;
    }

    setSheetActive(false);
    if (navigate && nowPlayingRef.current) {
      pendingFocusRestore.current = true;
      router.replace(returnToRef.current, { scroll: false });
    } else {
      requestAnimationFrame(() => {
        const preferred = focusReturn.current;
        const fallback = document.querySelector<HTMLElement>('[aria-label="Expand player"]');
        (preferred?.isConnected ? preferred : fallback)?.focus({ preventScroll: true });
      });
    }
  }, [router, writeSheetProgress]);

  const settleSheet = useCallback((destination: number, velocity = 0, navigate = true) => {
    if (sheetFrame.current !== null) cancelAnimationFrame(sheetFrame.current);
    sheetFrame.current = null;
    measureSheetArtwork();
    sheetTarget.current = destination;
    setSheetActive(true);

    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      sheetFrame.current = null;
      finishSheet(destination, navigate);
      return;
    }

    let spring = { position: sheetProgress.current, velocity };
    let previous = performance.now();
    const frame = (time: number) => {
      const elapsed = Math.min(time - previous, 32);
      previous = time;
      spring = stepPlayerSheetSpring(spring, destination, elapsed);
      writeSheetProgress(spring.position);
      if (Math.abs(spring.position - destination) < 0.001 && Math.abs(spring.velocity) < 0.01) {
        sheetFrame.current = null;
        finishSheet(destination, navigate);
      } else {
        sheetFrame.current = requestAnimationFrame(frame);
      }
    };
    sheetFrame.current = requestAnimationFrame(frame);
  }, [finishSheet, measureSheetArtwork, writeSheetProgress]);

  const expandPlayer = useCallback((opener?: HTMLElement | null) => {
    if (!nowPlayingRef.current) {
      const destination = `${pathname}${location.search}`;
      returnToRef.current = destination;
      setReturnTo(destination);
      pageScrollPosition.current = document.querySelector<HTMLElement>(".listening-content")?.scrollTop ?? 0;
    }
    focusReturn.current = opener ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    settleSheet(1);
  }, [pathname, settleSheet]);

  const collapsePlayer = useCallback(() => settleSheet(0), [settleSheet]);

  const onSheetPointerDown = useCallback((event: ReactPointerEvent<HTMLElement>) => {
    if (!event.isPrimary || event.button !== 0 || gesture.current) return;
    const target = event.target instanceof Element ? event.target : null;
    const handle = target?.closest("[data-player-drag-handle]");
    const dragRegion = target?.closest("[data-player-drag-region]");
    const dragSurface = target?.closest("[data-player-drag-surface]");
    const scrollTarget = target?.closest("[data-player-sheet-scroll]");
    const scrollRegion = scrollTarget instanceof HTMLElement ? scrollTarget : null;
    if (!handle && !dragRegion && !dragSurface && !scrollRegion) return;
    if (target?.closest("button,input,select,textarea,[role=button],[role=menuitem],[contenteditable=true]") && !handle) return;
    if (scrollRegion && (scrollRegion.scrollTop > 0 || !nowPlayingRef.current)) return;
    if (nowPlayingRef.current) measureSheetArtwork();
    suppressClick.current = false;
    if (suppressClickTimer.current !== null) window.clearTimeout(suppressClickTimer.current);
    const time = performance.now();
    const currentTarget = event.currentTarget;
    const captureTarget = target?.closest<HTMLElement>("a[href]") ?? currentTarget;
    if (!scrollRegion) {
      try { captureTarget.setPointerCapture(event.pointerId); } catch { /* The pointer may already have been canceled. */ }
    }
    gesture.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      startProgress: sheetProgress.current,
      travel: Math.max(1, Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--player-collapse-offset")) || window.innerHeight),
      origin: currentTarget,
      captureTarget,
      scrollCollapse: Boolean(scrollRegion),
      active: false,
      samples: [{ y: event.clientY, time }],
    };
  }, [measureSheetArtwork]);

  const onSheetPointerMove = useCallback((event: ReactPointerEvent<HTMLElement>) => {
    const current = gesture.current;
    if (!current || event.pointerId !== current.pointerId) return;
    const deltaX = event.clientX - current.startX;
    const deltaY = event.clientY - current.startY;
    if (!current.active) {
      if (Math.abs(deltaX) < 6 && Math.abs(deltaY) < 6) return;
      if (Math.abs(deltaY) <= Math.abs(deltaX) * 1.15) {
        gesture.current = null;
        return;
      }
      if (current.scrollCollapse && deltaY < 0) {
        gesture.current = null;
        return;
      }
      if (window.getSelection() && !window.getSelection()?.isCollapsed) {
        gesture.current = null;
        return;
      }
      if (sheetFrame.current !== null) cancelAnimationFrame(sheetFrame.current);
      sheetFrame.current = null;
      current.active = true;
      current.startProgress = sheetProgress.current;
      current.startY = event.clientY;
      current.samples = [];
      setSheetActive(true);
      if (!nowPlayingRef.current) {
        focusReturn.current = current.origin;
        const destination = `${pathname}${location.search}`;
        returnToRef.current = destination;
        setReturnTo(destination);
        pageScrollPosition.current = document.querySelector<HTMLElement>(".listening-content")?.scrollTop ?? 0;
      }
      if (!current.captureTarget.hasPointerCapture(event.pointerId)) {
        try { current.captureTarget.setPointerCapture(event.pointerId); } catch { /* The browser may have taken over scrolling. */ }
      }
      if (!current.scrollCollapse && event.nativeEvent.cancelable) event.preventDefault();
    }
    const time = performance.now();
    current.samples.push({ y: event.clientY, time });
    while (current.samples.length > 2 && time - (current.samples[0]?.time ?? time) > 120) current.samples.shift();
    writeSheetProgress(playerSheetProgress(current.startProgress, current.startY, event.clientY, current.travel));
  }, [pathname, writeSheetProgress]);

  const suppressNextClick = useCallback(() => {
    suppressClick.current = true;
    if (suppressClickTimer.current !== null) window.clearTimeout(suppressClickTimer.current);
    suppressClickTimer.current = window.setTimeout(() => { suppressClick.current = false; }, 500);
  }, []);

  const onSheetPointerUp = useCallback((event: ReactPointerEvent<HTMLElement>) => {
    const current = gesture.current;
    if (!current || event.pointerId !== current.pointerId) return;
    gesture.current = null;
    if (!current.active) return;
    suppressNextClick();
    const velocity = playerSheetReleaseVelocity(current.samples, current.travel, performance.now());
    settleSheet(playerSheetDestination(sheetProgress.current, velocity), velocity);
  }, [settleSheet, suppressNextClick]);

  const onSheetPointerCancel = useCallback((event: ReactPointerEvent<HTMLElement>) => {
    const current = gesture.current;
    if (!current || event.pointerId !== current.pointerId) return;
    gesture.current = null;
    if (!current.active) return;
    suppressNextClick();
    settleSheet(playerSheetDestination(sheetProgress.current, 0), 0);
  }, [settleSheet, suppressNextClick]);

  const onSheetLostPointerCapture = useCallback((event: ReactPointerEvent<HTMLElement>) => {
    const current = gesture.current;
    if (!current || event.pointerId !== current.pointerId) return;
    gesture.current = null;
    if (current.active) {
      suppressNextClick();
      settleSheet(playerSheetDestination(sheetProgress.current, 0), 0);
    }
  }, [settleSheet, suppressNextClick]);

  const onSheetClickCapture = useCallback((event: ReactMouseEvent<HTMLElement>) => {
    if (!suppressClick.current) return;
    event.preventDefault();
    event.stopPropagation();
    suppressClick.current = false;
    if (suppressClickTimer.current !== null) window.clearTimeout(suppressClickTimer.current);
  }, []);

  const command = useCallback((command: PlayerCommand): Promise<boolean> => {
    // A Jam owns transport while the listener is in one.
    if (jamBridge.intercept(command)) return Promise.resolve(true);
    if (!engine.current) { setError("The player is still starting. Try again in a moment."); return Promise.resolve(false); }
    setError(null);
    const id = randomId();
    // Choosing a song here ends playing along with another device or member.
    if (endsAlong(command)) stopPlayingAlong(engine.current);
    if (["play", "collection", "mix", "next-in-queue", "add-to-queue"].includes(command.action)) { selectionRequest.current = id; setBusy(true); }
    return engine.current.execute(command).then(() => true).catch((error: unknown) => {
      if (error instanceof DOMException && error.name === "AbortError") return false;
      const message = playbackMessage(error);
      if (!(error instanceof Error) || message !== error.message) quiet(error);
      setError(message);
      return false;
    }).finally(() => {
      if (selectionRequest.current === id) { selectionRequest.current = null; setBusy(false); }
    });
  }, []);
  // The plugin for singing went away, and with it the button that turns it off.
  const sings = useVoice() !== null || state.sing === undefined;
  useEffect(() => { if (!sings) void command({ action: "sing", value: null }); }, [sings, command]);

  const enqueue = useCallback(async (items: PlayerItem[], next = false) => {
    const add = remote.current?.control;
    for (const item of next ? [...items].reverse() : items) {
      const asked: PlayerCommand = { action: next ? "next-in-queue" : "add-to-queue", item };
      if (!(add && jamBridge.intercept(asked)) && !await (add ?? command)(asked)) return false;
    }
    return true;
  }, [command]);

  useEffect(() => {
    if (!first.current || !second.current) return;
    const history = new ListeningHistory((event) => {
      if (!navigator.onLine) return;
      void fetch("/api/music/history", { method: "POST", cache: "no-store", keepalive: true,
        headers: { "content-type": "application/json" }, body: JSON.stringify(event) }).then((response) => {
        if (!response.ok) throw new Error("Listening history could not be saved.");
      }).catch((error: unknown) => quiet(error));
    });
    const player = new NativePlayer({ memberId, elements: [first.current, second.current], error: setError, quiet,
      update: (state) => {
        setState(state); setSteady((old) => samePlayer(old, state) ? old : state);
        // Muted, this tab only keeps time with a Jam that plays elsewhere.
        if (historyEnabled && !playAlong.device) history.update(first.current?.muted || !getSaveHistory() ? { ...state, playing: false } : state);
      },
      media: (command) => {
        if (jamBridge.intercept(command)) return true;
        if (endsAlong(command)) stopPlayingAlong(player);
        return false;
      },
      source: async (track, format) => {
        if (!navigator.onLine) throw new Error("Reconnect to play this song.");
        return `/api/player/audio/${track.id}${format === "mp3" ? "?format=mp3" : soundFormat(getSound(), !!first.current?.canPlayType('audio/ogg; codecs="opus"'))}`;
      },
      // Safari has no four-channel Opus.
      sing: !navigator.vendor.startsWith("Apple") && first.current.canPlayType('audio/ogg; codecs="opus"') ? async (id) => {
        const response = await fetch(singCopy(id), { method: "POST", signal: AbortSignal.timeout(5000) });
        if (!response.ok) throw new Error("No copy to sing to");
        return await response.json() as { state: SingCopy };
      } : undefined,
      analysis: analysisEnabled ? async (id) => {
        if (!navigator.onLine) return null;
        const response = await fetch(`/api/player/analysis/${id}`, { cache: "no-store", signal: AbortSignal.timeout(10_000) });
        if (!response.ok) throw new Error("Track analysis could not load. Smart Fades will use a short fixed fallback.");
        const body = await response.json();
        return body.result ? playerAnalysisSchema.parse(body.result) : null;
      } : undefined,
    });
    engine.current = player;
    const controller = new AbortController();
    const items = async (ids: string[], signal?: AbortSignal) => {
      const result: PlayerItem[] = [];
      for (let start = 0; start < ids.length; start += 5000) {
        signal?.throwIfAborted();
        const response = await fetch("/api/player/items", { method: "POST", headers: { "content-type": "application/json" },
          body: JSON.stringify({ ids: ids.slice(start, start + 5000) }), signal });
        const body = await response.json().catch(() => ({}));
        if (!response.ok) throw new Error(body.error ?? "The device queue could not load.");
        result.push(...body.items.map((item: unknown) => playerItemSchema.parse(item)));
      }
      return result;
    };
    // Asked from another device, with the same say in a Jam as the buttons here.
    const act = async (command: PlayerCommand) => { if (!jamBridge.intercept(command)) await player.execute(command); };
    const devices = devicesEnabled ? startDeviceBridge({ memberId, inJam: jamBridge.active, getState: () => {
        const state = player.getDeviceState();
        return { ...state, along: playAlong.device, with: playAlong.person, startedAt: playAlong.startedAt(getLocalDeviceId(), player.alongState().position, state.playing) };
      }, error: setError, quiet,
      execute: async (command, signal) => {
        signal?.throwIfAborted();
        if (command.action === "handoff") throw new Error("Use the explicit handoff command.");
        // Asked for something else from another device, it stops playing along with a member.
        if (playAlong.person && !["play", "pause", "volume", "sleep", "along"].includes(command.action)) stopPlayingAlong(player);
        if (command.action === "queue-edit") {
          const { edit } = command;
          if (edit.action === "append") {
            const [track] = await items([edit.trackId], signal);
            if (!track) throw new Error("This song is not available.");
            await act({ action: edit.next ? "next-in-queue" : "add-to-queue", item: track });
          } else if (edit.action === "clear") await act({ action: "clear" });
          else if ("entryId" in edit) {
            await act(edit.action === "remove" ? { action: "remove", queueId: edit.entryId } : { action: "move", queueId: edit.entryId, before: edit.before });
          } else {
            const { queue, queueOffset } = player.getState();
            const queueId = queue[deviceQueueEntry(queue.map((track) => track.id), queueOffset, edit.index, edit.trackId)]!.queueId!;
            if (edit.action === "move") {
              const before = queue[edit.before - queueOffset]?.queueId;
              if (!before) throw new Error("The queue changed. Try again.");
              await act({ action: "move", queueId, before });
            } else await act({ action: edit.action === "play" ? "skip" : "remove", queueId });
          }
        } else if (command.action === "queue") {
          if (!command.trackIds.length) { await player.execute({ action: "items", items: [] }); return; }
          const previous = player.getState();
          const tracks = await items(command.trackIds, signal); signal?.throwIfAborted();
          const cancel = () => player.pause(); signal?.addEventListener("abort", cancel, { once: true });
          try {
            await player.execute({ action: "items", items: tracks, index: command.currentIndex, paused: !previous.playing,
              position: tracks[command.currentIndex]?.id === previous.track?.id ? previous.time : 0 });
            signal?.throwIfAborted();
          } finally { signal?.removeEventListener("abort", cancel); }
        } else if (command.action === "along") {
          if (!command.value) { stopPlayingAlong(player); player.pause(); return; }
          if (jamBridge.active()) throw new Error("That device is in a Jam.");
          history.flush();
          if (!playAlong.on) player.pause();
          if (player.getState().slept) player.sleepUntil(null);
          playAlong.join();
          const deadline = Date.now() + 8000;
          while (playAlong.on && !player.isFollowing || player.getState().loading) {
            if (Date.now() > deadline) break;
            signal?.throwIfAborted();
            await new Promise((resolve) => setTimeout(resolve, 100));
          }
          if (player.isFollowing && (player.getState().playing || playAlong.found && !playAlong.leading)) return;
          stopPlayingAlong(player); player.pause();
          throw new Error("Press Play in Mint on that device once, then try again.");
        } else if (command.action === "play") await act({ action: "resume" });
        else if (command.action === "seek") await act({ action: "seek", value: command.value * 1000 });
        else if (command.action === "shuffle") {
          if (player.getState().shuffle !== !!command.value) await act({ action: "shuffle" });
        } else if (command.action === "repeat") {
          for (let steps = (command.value - player.getState().repeat + 3) % 3; steps > 0; steps--) await act({ action: "repeat" });
        }
        else {
          await act(command);
          // The music moved to another device, and its sleep timer went along.
          if (command.action === "pause" && command.expected) player.sleepUntil(null);
        }
      },
      applyHandoff: async (handoff, signal) => {
        if (handoff.playing && playAlong.on) stopPlayingAlong(player);
        if (handoff.queueContext) {
          await player.execute({ action: "context", context: handoff.queueContext, position: handoff.position * 1000, paused: true, repeat: handoff.repeat });
        } else {
          const tracks = await items(handoff.queue, signal);
          signal?.throwIfAborted();
          await player.execute({ action: "items", items: tracks, index: handoff.currentIndex, position: handoff.position * 1000,
            paused: true, shuffle: handoff.shuffle, repeat: handoff.repeat });
        }
        signal?.throwIfAborted();
        const cancel = () => player.pause();
        signal?.addEventListener("abort", cancel, { once: true });
        try {
          if (handoff.playing) {
            await player.execute({ action: "resume" }); signal?.throwIfAborted();
            if (!player.getState().playing) throw new Error("That device can’t start by itself yet. Tap Play there once, then try again.");
            if (handoff.sleepAt) player.sleepUntil(handoff.sleepAt);
          }
        } finally { signal?.removeEventListener("abort", cancel); }
      },
    }) : null;
    const detachCast = attachCast(player, setError);
    const stopFollowing = followAlong(player, items, quiet);
    const outage = createOutage();
    const verify = async () => {
      try {
        const response = await fetch("/api/player/session", { cache: "no-store", signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10_000)]) });
        if (controller.signal.aborted) return;
        if (unanswered(response.status)) throw new Error(`The server answered ${response.status}.`);
        if (response.status === 401) {
          player.revoke("Playback access has expired. Sign in again.");
          window.dispatchEvent(new Event("mint:session-expired"));
        }
        else if (!response.ok) player.revoke("Mint could not verify playback access. Check your connection and press Play to retry.");
        else if ((await response.json()).memberId !== memberId) {
          player.revoke("The signed-in account changed. Reload Mint before listening.");
          window.dispatchEvent(new Event("mint:session-expired"));
        }
        outage.over();
      } catch (error) {
        // Music plays on through a restart. Only a real "no" stops it at once.
        if (controller.signal.aborted || !outage.lasted()) return;
        console.error("Playback verification failed", error);
        player.revoke("Mint could not verify playback access. Reconnect and try again.");
      }
    };
    void verify();
    const timer = setInterval(() => { if (!document.hidden || player.getState().playing || apps.get().playing?.now.playing) void verify(); }, 15_000);
    const channel = "BroadcastChannel" in window ? new BroadcastChannel("mint-access") : null;
    if (channel) channel.onmessage = (event) => { if (event.data?.type === "sign-out") player.revoke("You signed out in another Mint tab."); };
    const pagehide = () => { player.pause(); history.flush(); };
    const privacyChanged = () => history.reset();
    window.addEventListener("pagehide", pagehide);
    window.addEventListener("mint:private-session", privacyChanged);
    return () => {
      controller.abort(); clearInterval(timer); window.removeEventListener("pagehide", pagehide);
      window.removeEventListener("mint:private-session", privacyChanged);
      history.flush(); channel?.close(); devices?.dispose(); stopFollowing(); detachCast(); player.dispose(); engine.current = null;
    };
  }, [memberId, devicesEnabled, historyEnabled, analysisEnabled]);
  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented && !selection && !(event.target instanceof Element && event.target.closest("dialog[open]")) && (nowPlaying || sheetActive)) {
        event.preventDefault();
        collapsePlayer();
      }
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [collapsePlayer, nowPlaying, selection, sheetActive]);
  const previousRoute = useRef(false);
  useEffect(() => {
    if (previousRoute.current === nowPlaying) return;
    previousRoute.current = nowPlaying;
    if (nowPlaying) {
      if (sheetProgress.current < 0.999) settleSheet(1, 0, false);
    } else if (sheetProgress.current > 0.001) {
      settleSheet(0, 0, false);
    }
  }, [nowPlaying, settleSheet]);
  useEffect(() => {
    if (nowPlaying || !pendingFocusRestore.current) return;
    pendingFocusRestore.current = false;
    requestAnimationFrame(() => {
      const preferred = focusReturn.current;
      const fallback = document.querySelector<HTMLElement>('[aria-label="Expand player"]');
      (preferred?.isConnected ? preferred : fallback)?.focus({ preventScroll: true });
    });
  }, [nowPlaying]);
  useEffect(() => {
    const app = document.querySelector<HTMLElement>(".app-shell");
    if (!app) return;
    app.inert = nowPlaying;
    return () => { app.inert = false; };
  }, [nowPlaying]);
  useEffect(() => {
    const dock = document.querySelector<HTMLElement>(".player-dock");
    measureSheet();
    const observer = dock && "ResizeObserver" in window ? new ResizeObserver(measureSheetArtwork) : null;
    if (dock) observer?.observe(dock);
    const resize = () => {
      measureSheetArtwork();
      const current = gesture.current;
      if (!current) return;
      gesture.current = null;
      if (current.active) {
        suppressNextClick();
        settleSheet(playerSheetDestination(sheetProgress.current, 0), 0);
      }
    };
    const visibility = () => {
      if (document.visibilityState !== "hidden") return;
      const current = gesture.current;
      gesture.current = null;
      if (sheetFrame.current !== null) cancelAnimationFrame(sheetFrame.current);
      sheetFrame.current = null;
      finishSheet(current?.active ? playerSheetDestination(sheetProgress.current, 0) : sheetTarget.current, true);
    };
    window.addEventListener("resize", resize);
    window.visualViewport?.addEventListener("resize", resize);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", resize);
      window.visualViewport?.removeEventListener("resize", resize);
      document.removeEventListener("visibilitychange", visibility);
      if (sheetFrame.current !== null) cancelAnimationFrame(sheetFrame.current);
      if (suppressClickTimer.current !== null) window.clearTimeout(suppressClickTimer.current);
    };
  }, [finishSheet, measureSheet, measureSheetArtwork, settleSheet, suppressNextClick]);
  const closeMenu = useCallback(() => {
    const returnTo = selection?.returnTo;
    setSelection(null);
    requestAnimationFrame(() => returnTo?.focus());
  }, [selection]);
  const queueSource = useCallback((): QueueSource => {
    const local = engine.current?.getDeviceState();
    return { queueId: local?.queueContext?.id, trackIds: local?.queue ?? [] };
  }, []);
  const menu = useCallback<PlayerContext["menu"]>((item, point, returnTo, options) => setSelection({ item, ...point, path: surface, returnTo: returnTo ?? null, options }), [surface]);
  const player = useMemo<PlayerContext>(() => ({ ready, busy, state: steady, command, enqueue, queueSource, menu }), [ready, busy, steady, command, enqueue, queueSource, menu]);
  const browse = (item: PlayerItem) => {
    if (item.type === "playlist") {
      router.push(`/app/collection/${encodeURIComponent(item.id)}`);
      return;
    }
    const query = new URLSearchParams({ type: item.type === "artist" ? "album" : "track" });
    const route = item.type === "artist" ? "artists" : "albums";
    router.push(`/app/library/${route}/${encodeURIComponent(item.id)}?${query}`);
  };

  return (
    <Context.Provider value={player}><Live.Provider value={state}>
      <HostProvider engine={engine} state={state} steady={steady} command={command} memberId={memberId}>
      <ShellContext.Provider value={{
        nowPlaying, sheetActive, measureSheetArtwork, ready, devicesEnabled, panel, setPanel, returnTo, rememberReturn, restorePageScroll, expandPlayer, collapsePlayer,
        onSheetPointerDown, onSheetPointerMove, onSheetPointerUp, onSheetPointerCancel, onSheetLostPointerCapture, onSheetClickCapture,
      }}>
        <AccountPlaybackProvider state={state} enabled={devicesEnabled} remote={remote}>{children}<SleepTimerHost /></AccountPlaybackProvider>
      </ShellContext.Provider>
      {createPortalSafe(
        <div className="contents">
          {error && <div role="alert" className="fixed top-3 right-3 left-3 z-[100] mx-auto flex max-w-2xl items-center gap-3 rounded-lg bg-elevated p-4 text-sm text-fg shadow-[0_12px_30px_-8px_#000] ring-1 ring-line">
            <p className="flex-1">{error}</p>
            <button aria-label="Dismiss message" onClick={() => setError(null)} className="rounded-full p-2 hover:bg-hover"><X className="size-4" /></button>
          </div>}
          <PlaylistPickerHost />
          <HostSheets />
          <PeekInsideHost />
          <VersionsHost />
          {selection && selection.path === surface && <TrackMenu selection={selection} close={closeMenu} command={command} enqueue={enqueue} browse={browse} discoveryEnabled={capabilities?.discovery !== false} />}
        </div>,
      )}
      <div className="hidden" data-player-mounted={ready ? "ready" : "loading"} />
      </HostProvider>
      <audio ref={first} id="mint-browser-audio" hidden />
      <audio ref={second} id="mint-browser-standby" hidden />
    </Live.Provider></Context.Provider>
  );
}

const subscribeNever = () => () => undefined;
function createPortalSafe(children: React.ReactNode) {
  return typeof document === "undefined" ? null : createPortal(children, document.body);
}
/** The sheet is fixed, so the first paint can stay in the tree and match the server. After mount it moves to the body so the app shell can be inert without freezing the player. */
function PlayerSheetSlot({ active, children }: { active: boolean; children: React.ReactNode }) {
  const mounted = useSyncExternalStore(subscribeNever, () => true, () => false);
  if (!active) return null;
  if (!mounted) return children;
  return createPortal(children, document.body);
}

/** Lyrics beside the page, or full screen on phones and for Sing. */
function StageLyrics({ close }: { close: () => void }) {
  const shell = useContext(ShellContext)!, player = useLivePlayer()!, account = useAccountPlayback();
  const mirror = account && !account.here ? account : null;
  const state = mirror?.state ?? player.state, command = mirror?.control ?? player.command, ready = mirror ? true : shell.ready;
  // The voice can only be turned down in a song that is playing here.
  const { speaker } = useCast(), canSing = !mirror && !speaker;
  const compact = useCompactViewport();
  const [stage, setStage] = useState(false);
  if (!compact && !stage) return <PlayerPanel title="Lyrics" close={close} flush><LyricsPanel state={state} command={command} canSing={canSing} onSing={() => setStage(true)} /></PlayerPanel>;
  return <LyricsOverlay state={state} command={command} canSing={canSing} close={compact ? close : () => setStage(false)} controls={<>
    <SeekControl key={state.track?.queueId ?? state.track?.id} state={state} ready={ready} command={command} previewMs={account?.scrubMs} onPreview={(milliseconds) => account?.preview(milliseconds)} />
    <PlaybackControls state={state} ready={ready} command={command} />
  </>} />;
}

export function MusicStage({ children }: { children: React.ReactNode }) {
  const shell = useContext(ShellContext)!;
  const { nowPlaying, sheetActive, ready, panel, setPanel, measureSheetArtwork, restorePageScroll } = shell;
  const player = useLivePlayer()!, account = useAccountPlayback();
  const sleep = sleepMenu(account && !account.here ? account.state : player.state);
  useLayoutEffect(() => {
    if (sheetActive || nowPlaying) measureSheetArtwork();
  }, [measureSheetArtwork, nowPlaying, player.state.track?.id, sheetActive]);
  useLayoutEffect(() => {
    if (!nowPlaying) restorePageScroll();
  }, [nowPlaying, restorePageScroll]);
  const closeQueue = useCallback(() => {
    setPanel(null);
    document.querySelector<HTMLButtonElement>(`button[aria-label="${panel === "queue" ? "Queue" : "Lyrics"}"]`)?.focus();
  }, [setPanel, panel]);
  return <div className="relative min-h-0 flex-1">
    <main id={nowPlaying ? undefined : "listening-content"} tabIndex={nowPlaying ? undefined : -1} className="listening-content h-full overflow-y-auto scrollbar-thin">{children}</main>
    <AppFrames />
    {!nowPlaying && !panel && <Companions />}
    {!nowPlaying && panel === "queue" && <PlayerPanel title="Queue" close={closeQueue}><PlayerQueue state={player.state} command={player.command} /></PlayerPanel>}
    {!nowPlaying && panel === "lyrics" && <StageLyrics close={closeQueue} />}
    <PlayerSheetSlot active={nowPlaying || sheetActive}>
      <NowPlaying
        state={player.state}
        ready={ready}
        devicesEnabled={shell.devicesEnabled}
        command={player.command}
        panel={panel}
        setPanel={setPanel}
        interactive={nowPlaying}
        onCollapse={shell.collapsePlayer}
        onPointerDown={shell.onSheetPointerDown}
        onPointerMove={shell.onSheetPointerMove}
        onPointerUp={shell.onSheetPointerUp}
        onPointerCancel={shell.onSheetPointerCancel}
        onLostPointerCapture={shell.onSheetLostPointerCapture}
        onClickCapture={shell.onSheetClickCapture}
        onMore={(track, button) => {
          const rect = button.getBoundingClientRect(); player.menu(track, { x: rect.x, y: rect.bottom }, button, sleep);
        }}
      />
    </PlayerSheetSlot>
  </div>;
}

export function PlayerBar() {
  const { state, ready, command } = useLivePlayer()!;
  const shell = useContext(ShellContext)!;
  const { panel, setPanel, nowPlaying, sheetActive, rememberReturn, expandPlayer } = shell;
  const account = useAccountPlayback();
  const mirror = account && !account.here ? account : null;
  const view = mirror?.state ?? state;
  const transport = mirror?.control ?? command;
  const track = view.track;
  const place = mirror?.deviceName ?? (account?.here ? account.deviceName : null);
  const where = place && track ? `${view.playing ? "Playing" : "Paused"} on ${place}` : null;
  const preview = (milliseconds: number | null) => (mirror ?? account)?.preview(milliseconds);
  const title = tabTitle(view);
  // A song that is still on its way shows here until it starts. What plays now plays on.
  const { waiting } = useImports();
  useEffect(() => {
    if (!title) return;
    const pageTitle = document.title;
    document.title = title;
    return () => { document.title = pageTitle; };
  }, [title]);
  usePlayerKeys(!nowPlaying, view, transport);
  return <section
    aria-label="Music player"
    aria-hidden={nowPlaying}
    data-sheet-active={sheetActive || undefined}
    data-player-drag-surface
    inert={nowPlaying}
    onPointerDown={shell.onSheetPointerDown}
    onPointerMove={shell.onSheetPointerMove}
    onPointerUp={shell.onSheetPointerUp}
    onPointerCancel={shell.onSheetPointerCancel}
    onLostPointerCapture={shell.onSheetLostPointerCapture}
    onClickCapture={shell.onSheetClickCapture}
    onClick={(event) => {
      const target = event.target instanceof Element ? event.target : null;
      if (!target?.closest("a,button,input,select,textarea,[role=button]")) expandPlayer(event.currentTarget);
    }}
    data-playing={view.playing || undefined}
    className="player-dock relative grid grid-cols-[minmax(0,1fr)_auto] items-center gap-2 border-t border-line/40 bg-bg px-3 py-3 md:col-span-2 lg:grid-cols-[minmax(0,1fr)_minmax(16rem,1.3fr)_auto] lg:gap-6 xl:grid-cols-[minmax(0,1fr)_minmax(18rem,1.3fr)_minmax(0,1fr)] lg:px-4 lg:py-2"
  >
    <MusicItem item={track} data-player-drag-surface className="dock-now flex min-w-0 items-center gap-3">
      <Link href="/app/now-playing" onClick={rememberReturn} aria-label="Expand player"
        onKeyDown={(event) => { if (event.key === "ArrowUp") { event.preventDefault(); expandPlayer(event.currentTarget); } }}
        className="player-mini-artwork shrink-0 rounded"><Artwork track={{ artworkUrl: (track ?? waiting)?.thumb ?? "" }} className="size-10 rounded lg:size-14" /></Link>
      <div className="min-w-0">
        <Link href="/app/now-playing" onClick={rememberReturn} className="block truncate text-sm font-semibold hover:underline">{(track ?? waiting)?.title ?? "Nothing playing"}</Link>
        <p aria-live="polite" className="mt-1 truncate text-xs text-muted">{waiting ? track ? <span className="text-mint">Next: {waiting.title}</span> : waiting.artist || "Starting…" : track ? <><ArtistLink item={track} />{where ? <span className="text-mint"> · {where}</span> : null}</> : ready ? "Choose a song to play" : "Connecting…"}</p>
      </div>
      {track && likeableTrack(track.id) && track.type === "track" && <LikeButton key={track.id} target={{ trackId: track.id }} title={track.title} size="sm" />}
      {track && <div className="hidden xl:block"><TrackMenuButton item={track} options={sleepMenu(view)} /></div>}
    </MusicItem>
    <div className="dock-controls flex items-center justify-end gap-2 lg:col-start-2 lg:row-start-1 lg:flex-col lg:gap-0">
      <PlaybackControls state={view} ready={mirror ? Boolean(track) : ready} command={transport} />
      <HostButton className="lg:hidden" />
      <Link href="/app/now-playing?tab=queue" onClick={rememberReturn} aria-label="Open queue" className="grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg lg:hidden"><ListMusic className="size-5" /></Link>
      <div className="hidden w-full lg:block"><SeekControl key={track?.queueId ?? track?.id ?? "empty"} state={view} ready={mirror ? Boolean(track) : ready} command={transport} previewMs={mirror?.scrubMs ?? account?.scrubMs} onPreview={preview} /></div>
    </div>
    <div className="dock-tools hidden min-w-0 items-center gap-2 lg:col-start-3 lg:row-start-1 lg:flex lg:justify-end">
      <Transport label="Lyrics" active={panel === "lyrics" || (!mirror && state.sing !== undefined)} disabled={mirror ? !track : !ready || !track} onClick={() => setPanel(panel === "lyrics" ? null : "lyrics")}><Mic2 /></Transport>
      <HostButton />
      <JamButton />
      <Transport label="Queue" active={panel === "queue"} disabled={!ready} onClick={() => setPanel(panel === "queue" ? null : "queue")}><ListMusic /></Transport>
      <PlayerDevices available={shell.devicesEnabled} className="grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg" />
      <div className="player-volume-group flex max-w-36 items-center gap-1">
        <Transport label={view.volume ? "Mute" : "Unmute"} disabled={mirror ? !track : !ready} onClick={() => toggleMute(view, transport)}>{view.volume ? <Volume2 /> : <VolumeX />}</Transport>
        <input aria-label="Volume" aria-valuetext={`${Math.round(view.volume)}%${place && mirror ? ` on ${place}` : ""}`} type="range" min="0" max="100" value={view.volume} disabled={mirror ? !track : !ready}
          style={{ "--seek-progress": `${view.volume}%` } as React.CSSProperties}
          onChange={(event) => void transport({ action: "volume", value: Number(event.target.value) })} className="player-seek player-volume h-8 min-w-0 w-16 xl:w-24" />
      </div>
    </div>
    {waiting && <div key={waiting.videoId} role="progressbar" aria-label={`Loading ${waiting.title}`} className="absolute inset-x-0 top-0 h-0.5 overflow-hidden bg-line"><div className="waiting-fill h-full origin-left bg-mint" /></div>}
    <div aria-hidden className="absolute inset-x-0 bottom-0 h-0.5 bg-line lg:hidden"><div className="h-full bg-mint" style={{ width: `${view.duration ? Math.min(100, (mirror?.scrubMs ?? account?.scrubMs ?? view.time) / view.duration * 100) : 0}%` }} /></div>
  </section>;
}

function TrackMenu({ selection, close, command, enqueue, browse, discoveryEnabled }: {
  selection: Menu; close: () => void; command: PlayerContext["command"]; enqueue: PlayerContext["enqueue"]; browse: (item: PlayerItem) => void;
  discoveryEnabled: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: Math.max(8, Math.min(selection.x, window.innerWidth - 272)), top: 8 });
  const item = selection.item;
  const router = useRouter();
  useEffect(() => {
    const menu = ref.current;
    if (!menu) return;
    const place = () => setPosition({
      left: Math.max(8, Math.min(selection.x, innerWidth - menu.offsetWidth - 8)),
      top: Math.max(8, Math.min(selection.y, innerHeight - menu.offsetHeight - 8)),
    });
    place();
    const observer = new ResizeObserver(place);
    observer.observe(menu);
    menu.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus();
    const dismiss = (event: PointerEvent) => { if (!menu.contains(event.target as Node)) close(); };
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" || event.key === "Tab") { if (event.key === "Escape") event.preventDefault(); close(); return; }
      const buttons = Array.from(menu.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'));
      const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
      if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
        event.preventDefault();
        buttons[event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 : (index + (event.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length]?.focus();
      }
    };
    const scrolled = (event: Event) => { if (!menu.contains(event.target as Node)) close(); };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", key);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", scrolled, true);
    return () => {
      observer.disconnect(); document.removeEventListener("pointerdown", dismiss); document.removeEventListener("keydown", key);
      window.removeEventListener("resize", close); window.removeEventListener("scroll", scrolled, true);
    };
  }, [selection, close]);
  const options = selection.options;
  const browserActions = useBrowserActions(), adminActions = useAdminActions();
  const removal = item.type === "track" && likeableTrack(item.id) ? { song: item.id, title: item.title }
    : item.type === "album" && item.id.startsWith("al_") ? { album: item.id, title: item.title } : null;
  const hrefArtist = options?.artistHref?.match(/\/app\/artist\/([^/?#]+)/)?.[1];
  // A saved song that is linked belongs to the artist of the song that describes it.
  const described = useDescribedArtist(item.type === "track" ? item.id : null);
  const artistHref = described ? `/app/artist/${encodeURIComponent(described)}` : options?.artistHref;
  const radioArtistId = described ?? catalogArtistId(item.type === "artist" ? item.id : null) ?? catalogArtistId(hrefArtist ? decodeURIComponent(hrefArtist) : null) ?? catalogArtistId(item.artistId);
  const radioSeed: RadioSeed | null = item.type === "playlist" ? null : {
    kind: item.type === "track" ? "song" : item.type, title: item.title, artistId: radioArtistId,
    artistName: item.type === "artist" ? item.title : item.artist,
    albumId: item.type === "album" && /^(MPRE|OLAK)/.test(item.id) ? item.id : null,
    song: item.type === "track" && item.id.startsWith("yt:") ? { videoId: item.id.slice(3), title: item.title, importable: true, artist: item.artist, thumbnail_url: item.thumb } : null,
  };
  const followId = item.type === "artist" && radioArtistId && canFollow(radioArtistId) ? radioArtistId : null;
  const { showToast } = useToast(), jam = useJamBadge();
  // A song not in Mint yet is saved first; an album only where it is one.
  const versionsOf = item.type === "track" ? likeableTrack(item.id) ? item.id : options?.trackId ?? null : item.type === "album" ? albumRef(item.id) : null;
  const versions = useVersionsOffered(!!versionsOf), onAlbum = item.albumId ?? options?.albumId;
  // A page of a plugin can only take what is in the library.
  const opened = !jam.active && (item.type === "track" ? likeableTrack(item.id) : !options?.resolve && !/^(MPRE|OLAK|MPLA|UC)/.test(item.id)), features = useFeatures();
  const opening = opened ? openingItems(features, item.type === "track" ? "song" : item.type, { kind: item.type === "track" ? "song" : item.type, id: item.id, title: item.title, ...(item.type === "track" ? { songs: [item.id] } : {}) }) : [];
  const share = item.type === "playlist" ? null : shareItem(item.type === "track" && item.artist ? `${item.title} — ${item.artist}` : item.title,
    item.type === "artist" ? artistPath(radioArtistId ?? item.id) : item.type === "album" ? albumPath(item.id)
      : options?.shareHref ?? songPath(item), showToast);
  const act = (action: PlayerCommand) => {
    close();
    const run = async (asked: PlayerCommand) => {
      if (asked.action !== "add-to-queue" && asked.action !== "next-in-queue") return (options?.command ?? command)(asked);
      const added = await enqueue([asked.item], asked.action === "next-in-queue");
      // A Jam says itself what happened.
      if (added && !jam.active) showToast(asked.action === "next-in-queue" ? "Playing next" : "Added to the queue", "success");
    };
    if (!options?.resolve || !("item" in action) || action.item !== item) { void run(action); return; }
    void options.resolve().then((resolved) => run({ ...action, item: resolved } as PlayerCommand))
      .catch((failure: unknown) => console.error("Song could not be added before playing", failure));
  };
  const menuClass = "w-full rounded px-3 py-2.5 text-left text-sm text-fg hover:bg-hover focus:bg-hover";
  return <div ref={ref} role="menu" aria-label={`Actions for ${item.title}`} style={position}
    onContextMenu={(event) => event.preventDefault()} className="fixed z-[110] max-h-[calc(100dvh-16px)] w-64 overflow-y-auto rounded-lg bg-elevated p-1.5 shadow-[0_14px_40px_-8px_#000] ring-1 ring-line [&>div:not(:empty)~div:not(:empty)]:mt-1 [&>div:not(:empty)~div:not(:empty)]:border-t [&>div:not(:empty)~div:not(:empty)]:border-line [&>div:not(:empty)~div:not(:empty)]:pt-1">
    <p className="truncate px-3 pb-1.5 pt-2.5 text-xs font-semibold text-muted">{item.title}</p>
    <div>
    <button role="menuitem" className={menuClass} onClick={() => act({ action: "play", item })}>Play {item.type === "track" ? "now" : item.type}</button>
    {item.type !== "track" && <button role="menuitem" className={menuClass} onClick={() => act({ action: "play", item, shuffle: true })}>Shuffle {item.type}</button>}
    <button role="menuitem" className={menuClass} onClick={() => act({ action: "next-in-queue", item })}>Play next</button>
    <button role="menuitem" className={menuClass} onClick={() => act({ action: "add-to-queue", item })}>Add to queue</button>
    </div>
    <TrackMusicActions key={item.id} item={item} close={close} discoveryAvailable={discoveryEnabled && !options?.resolve} hideRadio={!!browserActions}
      likeKey={options?.likeKey} resolveTrackId={options?.trackId} />
    <div>
    {item.type !== "track" && <button role="menuitem" className={menuClass} onClick={() => { close(); browse(item); }}>Open {item.type}</button>}
    {options?.albumHref ? <button role="menuitem" className={menuClass} onClick={() => { close(); router.push(options.albumHref!); }}>Go to album</button>
      : item.albumId && <button role="menuitem" className={menuClass} onClick={() => {
        close(); browse({ id: item.albumId!, type: "album", title: item.album ?? "Album", artist: item.artist });
      }}>Go to album</button>}
    {artistHref ? <button role="menuitem" className={menuClass} onClick={() => { close(); router.push(artistHref); }}>Go to artist</button>
      : item.artistId && <button role="menuitem" className={menuClass} onClick={() => {
        close(); browse({ id: item.artistId!, type: "artist", title: item.artist ?? "Artist" });
      }}>Go to artist</button>}
    {browserActions && radioSeed && canRadio(radioArtistId) && <button role="menuitem" className={menuClass} onClick={() => { close(); browserActions.startRadio(radioSeed); }}>
      Start {item.type === "track" ? "song" : item.type} radio</button>}
    {opening.map(({ key, label, onSelect }) => <button key={key} role="menuitem" className={menuClass} onClick={() => { close(); onSelect(); }}>{label}</button>)}
    {browserActions && followId && <button role="menuitem" className={menuClass} onClick={() => {
      close(); void browserActions.toggleFollow({ id: followId, name: item.title, thumbnailUrl: item.thumb });
    }}>{browserActions.following(followId) ? "Unfollow artist" : "Follow artist"}</button>}
    {share && <button role="menuitem" className={menuClass} onClick={() => { close(); share.onSelect(); }}>{share.label}</button>}
    {item.type === "track" && !item.id.startsWith("yt:") && <button role="menuitem" className={menuClass}
      onClick={() => { close(); openPeek(item); }}>Peek inside</button>}
    {versions && versionsOf && <button role="menuitem" className={menuClass} onClick={() => {
      close(); openVersions(typeof versionsOf === "object" ? { title: item.title, album: versionsOf }
        : { title: item.title, song: versionsOf, album: onAlbum ? albumRef(onAlbum) : null });
    }}>Versions</button>}
    {(!!options?.origin || !!options?.also?.length) && item.id.startsWith("yt:") && <button role="menuitem" className={menuClass}
      onClick={() => { close(); openPeek({ ...item, origin: options.origin, also: options.also }); }}>Song details</button>}
    </div>
    <div>
    {item.queueId && jamBridge.mayEdit(item.queueId) && <button role="menuitem" className={menuClass} onClick={() => act({ action: "remove", queueId: item.queueId! })}>Remove from queue</button>}
    {options?.extraActions?.map((action) => <button key={action.label} role="menuitem"
      className={`${menuClass} ${action.danger ? "text-danger!" : ""}`} onClick={() => { close(); action.onSelect(); }}>{action.label}</button>)}
    </div>
    <div>
    <FeatureActions item={item} close={close} className={menuClass} />
    {item.type === "track" && <button role="menuitem" className={menuClass} onClick={() => {
      close(); openReportIssue({ context: [item.title, item.artist].filter(Boolean).join(" — "), defaultCategory: "music-info",
        trackId: likeableTrack(item.id) ? item.id : null });
    }}>Report a problem</button>}
    {adminActions && removal && "song" in removal && <button role="menuitem" className={menuClass} onClick={() => {
      close(); adminActions.versions(item);
    }}>Pick another version</button>}
    {adminActions && removal && <button role="menuitem" className={`${menuClass} text-danger!`} onClick={() => {
      close(); adminActions.remove(removal);
    }}>Remove from Mint</button>}
    </div>
  </div>;
}

export function TrackMenuButton({ item, options, className }: { item: PlayerItem; options?: TrackMenuOptions; className?: string }) {
  const player = usePlayer();
  if (!player) return null;
  return <button type="button" aria-label={`More options for ${item.title}`} aria-haspopup="menu" onClick={(event) => {
    const rect = event.currentTarget.getBoundingClientRect();
    player.menu(item, { x: rect.x, y: rect.bottom }, event.currentTarget, options);
  }} className={`grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-elevated hover:text-fg focus-visible:outline-2 focus-visible:outline-mint ${className ?? ""}`}><MoreHorizontal className="size-4" aria-hidden /></button>;
}
