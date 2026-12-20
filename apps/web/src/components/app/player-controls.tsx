"use client";

import React, { useEffect, useState, useSyncExternalStore } from "react";
import { Loader2, Pause, Play, Repeat, Repeat1, Shuffle, SkipBack, SkipForward } from "lucide-react";
import { getSmartShuffle, setSmartShuffle, subscribeSmartShuffle } from "@/lib/shuffle-mode";
import { formatDuration } from "@/lib/format";
import type { PlayerCommand, PlayerState } from "@/lib/player-protocol";
import { useLook } from "@/lib/look";
import { nextStart, type SongShape } from "@mint/client/song-shape";

/** What the browser tab says while music plays; null keeps the page's own title. */
export function tabTitle({ playing, loading, track }: PlayerState) {
  return track && (playing || loading) ? [track.title, track.artist].filter(Boolean).join(" · ") : null;
}

const timestamp = (ms: number) => ms >= 1000 ? formatDuration(Math.floor(ms / 1000)) : "0:00";

export function Transport({ children, label, active, disabled, onClick, className = "inline-flex" }: {
  children: React.ReactNode; label: string; active?: boolean; disabled?: boolean; onClick: () => void; className?: string;
}) {
  return <button type="button" aria-label={label} title={label} aria-pressed={active} disabled={disabled} onClick={onClick}
    className={`relative size-11 shrink-0 items-center justify-center rounded-full transition-colors hover:bg-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:cursor-not-allowed disabled:opacity-40 [&>svg]:size-5 ${active ? "text-mint" : "text-muted hover:text-fg"} ${className}`}>{children}{active && <span aria-hidden="true" className="absolute bottom-1 size-1 rounded-full bg-mint" />}</button>;
}

/** Shuffle arrows with a four-point sparkle replacing the upper-left stub, as Spotify draws Smart Shuffle. */
function SmartShuffleIcon() {
  return <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
    <path d="M6 1.5Q6.9 5.1 10.5 6Q6.9 6.9 6 10.5Q5.1 6.9 1.5 6Q5.1 5.1 6 1.5Z" fill="currentColor" strokeWidth="1" />
    <path d="M2 20h1.4c1.3 0 2.5-.6 3.3-1.7l6.1-8.6c.7-1.1 2-1.7 3.3-1.7H21" />
    <path d="m18 5 3.5 3.5L18 12" />
    <path d="M21.5 20h-5.4c-1.3 0-2.6-.7-3.3-1.8l-.5-.8" />
    <path d="m18 16.5 3.5 3.5-3.5 3.5" />
  </svg>;
}

/** Most songs start at once, so a spinner only shows once the wait is long enough to notice. */
function useSlowLoading(loading = false) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!loading) return;
    const timer = setTimeout(() => setSlow(true), 300);
    return () => { clearTimeout(timer); setSlow(false); };
  }, [loading]);
  return loading && slow;
}

/** Off -> shuffle -> smart shuffle -> off. */
export function cycleShuffle(state: PlayerState, command: (command: PlayerCommand) => unknown) {
  if (state.shuffle && !getSmartShuffle()) { setSmartShuffle(true); return; }
  setSmartShuffle(false);
  void command({ action: "shuffle" });
}

export function PlaybackControls({ state, ready, command, expanded = false }: {
  state: PlayerState; ready: boolean; command: (command: PlayerCommand) => void; expanded?: boolean;
}) {
  const disabled = !ready || !state.track;
  const loading = useSlowLoading(state.loading);
  const iconSize = expanded ? "size-7" : "size-5";
  const smart = useSyncExternalStore(subscribeSmartShuffle, getSmartShuffle, () => false) && state.shuffle;
  return <div className={`flex items-center justify-center ${expanded ? "gap-1 sm:gap-3" : "gap-1"}`}>
    <Transport label={smart ? "Smart shuffle on" : state.shuffle ? "Shuffle on" : "Shuffle off"} active={state.shuffle} disabled={disabled}
      onClick={() => cycleShuffle(state, command)} className={expanded ? "inline-flex" : "hidden sm:inline-flex"}>
      {smart ? <SmartShuffleIcon /> : <Shuffle />}
    </Transport>
    <Transport label="Previous track" disabled={disabled} onClick={() => command({ action: "previous" })} className={expanded ? "inline-flex" : "hidden sm:inline-flex"}><SkipBack /></Transport>
    <button type="button" aria-label={state.playing ? "Pause" : "Play"} aria-busy={loading} disabled={disabled} onClick={() => command({ action: "toggle" })}
      className={`play-button grid shrink-0 place-items-center rounded-full bg-fg text-bg transition-[background-color,transform] hover:bg-mint focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint active:scale-95 disabled:cursor-not-allowed disabled:opacity-40 ${expanded ? "size-16" : "size-11"}`}>
      {loading ? <Loader2 className={`${iconSize} animate-spin motion-reduce:animate-none`} aria-hidden />
        : state.playing ? <Pause className={iconSize} fill="currentColor" /> : <Play className={iconSize} fill="currentColor" />}
    </button>
    <Transport label="Next track" disabled={disabled} onClick={() => command({ action: "next" })}><SkipForward /></Transport>
    <Transport label={state.repeat === 1 ? "Repeat one" : state.repeat === 2 ? "Repeat all" : "Repeat off"} active={state.repeat > 0} disabled={disabled} onClick={() => command({ action: "repeat" })} className={expanded ? "inline-flex" : "hidden sm:inline-flex"}>{state.repeat === 1 ? <Repeat1 /> : <Repeat />}</Transport>
  </div>;
}

const seekMap = (bands: SongShape["bands"]) =>
  `linear-gradient(to right, ${bands.map(({ from, to, color }) => `${color}99 ${(from * 100).toFixed(2)}% ${(to * 100).toFixed(2)}%`).join(", ")})`;

export function SeekControl({ state, ready, command, previewMs = null, onPreview, stacked = false, shape }: {
  /** Times sit under the bar, the second as time remaining, like Spotify's phone player. */
  stacked?: boolean;
  /** If asked for in Settings: colours the parts of the song still to come, and offers the chorus or best bit. Only with `stacked`. */
  shape?: SongShape | null;
  state: PlayerState; ready: boolean; command: (command: PlayerCommand) => void;
  /** Position another device is dragging, in milliseconds. */
  previewMs?: number | null;
  onPreview?: (milliseconds: number | null) => void;
}) {
  const [draft, setDraft] = useState<number | null>(null);
  const shown = draft ?? previewMs ?? state.time;
  // Blur, key-up and pointer-up all land here; only a real drag may seek or tell other devices the drag ended.
  const seek = () => {
    if (draft === null) return;
    onPreview?.(null);
    command({ action: "seek", value: draft });
    setDraft(null);
  };
  const look = useLook(), known = state.duration ? shape : null;
  const bands = (look.songParts && known?.bands) || [], jump = look.chorusButton && known?.jump;
  if (stacked) return <div className="block w-full text-xs text-muted tabular">
    <input aria-label="Seek" aria-valuetext={`${timestamp(shown)} of ${timestamp(state.duration)}`} type="range" min="0" max={state.duration || 1} step="1000"
      value={Math.min(shown, state.duration || shown)} disabled={!ready || !state.track || !state.duration}
      style={{ "--seek-progress": `${state.duration ? Math.max(0, Math.min(100, shown / state.duration * 100)) : 0}%`, ...(bands.length ? { "--seek-map": seekMap(bands) } : {}) } as React.CSSProperties}
      onChange={(event) => { const next = Number(event.target.value); setDraft(next); onPreview?.(next); }} onPointerUp={seek} onKeyUp={seek} onBlur={seek} onPointerCancel={() => { setDraft(null); onPreview?.(null); }}
      className="player-seek block h-6 w-full cursor-pointer accent-mint" />
    <span className="flex justify-between"><span>{timestamp(shown)}</span>
      {jump && <button type="button" aria-label={`Skip to the ${jump.label.toLowerCase()}`} disabled={!ready} onClick={() => command({ action: "seek", value: Math.round(nextStart(jump.starts, state.time / 1000) * 1000) })}
        className="-my-2 rounded-full px-4 py-2 font-bold text-[#ff8ac4] hover:text-fg focus-visible:outline-2 focus-visible:outline-mint">{jump.label}</button>}
      <span>-{timestamp(Math.max(0, state.duration - shown))}</span></span>
  </div>;
  return <label className="flex w-full items-center gap-2 text-[11px] text-muted tabular">
    <span className="w-9 shrink-0 text-right">{timestamp(shown)}</span><span className="sr-only">Seek</span>
    <input aria-label="Seek" aria-valuetext={`${timestamp(shown)} of ${timestamp(state.duration)}`} type="range" min="0" max={state.duration || 1} step="1000"
      value={Math.min(shown, state.duration || shown)} disabled={!ready || !state.track || !state.duration}
      style={{ "--seek-progress": `${state.duration ? Math.max(0, Math.min(100, shown / state.duration * 100)) : 0}%` } as React.CSSProperties}
      onChange={(event) => { const next = Number(event.target.value); setDraft(next); onPreview?.(next); }} onPointerUp={seek} onKeyUp={seek} onBlur={seek} onPointerCancel={() => { setDraft(null); onPreview?.(null); }}
      className="player-seek h-8 min-w-0 flex-1 cursor-pointer accent-mint" />
    <span className="w-9 shrink-0">{timestamp(state.duration)}</span>
  </label>;
}
