"use client";
import type { TrackView } from "@mint/core/events";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import clsx from "clsx";
import { EyeOff, Play, Search, Shuffle, X } from "lucide-react";
import { prioritizeSong } from "@/browser/catalog-api";
import { type Stage } from "@mint/core/stages";
import { useOptionalRealtime } from "../realtime";
import { Artwork } from "@/components/artwork";
import { formatDuration } from "@/lib/format";
import { trackPlayerItem, type PlayerCollection, type PlayerItem } from "@/lib/player-protocol";
import { PageArt } from "./page-wash";
import { LikeButton } from "./like-button";
import { TrackMenuButton, usePlayer, type TrackMenuOptions } from "./player";
import { ArtistLink } from "./music-links";
import { MusicItem } from "./music-item";
import { useReorder } from "./reorder";
import type { Landing } from "@mint/client/reorder";

/** The top of every album, playlist, station and chart: cover, kind, title, description and byline, straight on the page. */
export function CollectionHeader({
  title,
  artworkUrl,
  artwork,
  eyebrow,
  metadata,
  description,
  actions,
}: {
  title: ReactNode;
  /** The cover, which also colours the page. */
  artworkUrl?: string | null;
  /** Drawn instead of the plain cover. */
  artwork?: ReactNode;
  eyebrow?: ReactNode;
  metadata?: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <header className="collection-hero mb-6">
      <PageArt src={artworkUrl} />
      <div className="collection-hero-art">
        {artwork ?? <Artwork track={{ artworkUrl: artworkUrl ?? "" }} eager className="size-full rounded-none" />}
      </div>
      <div className="min-w-0 flex-1">
        {eyebrow && <div className="mb-1 flex flex-wrap items-center gap-2">{eyebrow}</div>}
        {typeof title === "string" ? <h1 className={playlistTitle}>{title}</h1> : title}
        {description && <div className="mt-2 max-w-prose text-sm leading-relaxed text-muted">{description}</div>}
        {metadata && <div className="mt-2 text-sm text-muted">{metadata}</div>}
        {actions && <div className="mt-4 flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
    </header>
  );
}

export const playlistTitle = "break-words font-extrabold tracking-tight";

/** Who made it, then how much there is. */
export function PlaylistByline({ name, avatars, extra, songs, duration }: { name: ReactNode; avatars?: ReactNode; extra?: ReactNode; songs: number; duration?: string | null }) {
  return <div className="flex flex-wrap items-center gap-2">
    {avatars}
    <span className="font-semibold text-fg">{name}</span>
    {extra}
    <span aria-hidden>·</span>
    <span>{songs === 1 ? "1 song" : `${songs.toLocaleString()} songs`}{duration && `, ${duration}`}</span>
  </div>;
}

/** Play, shuffle, then anything else a page offers. */
export function PlaylistActions({ title, disabled, onPlay, onShuffle, children, className = "mb-6" }: { title: string; disabled: boolean; onPlay: () => void; onShuffle: () => void; children?: ReactNode; className?: string }) {
  return <div className={`flex flex-wrap items-center gap-3 ${className}`}>
    <button type="button" aria-label={`Play ${title}`} disabled={disabled} onClick={onPlay}
      className="grid size-14 place-items-center rounded-full bg-mint text-mint-ink shadow-lg hover:scale-105 hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40 motion-reduce:hover:scale-100">
      <Play className="size-6 fill-current" aria-hidden />
    </button>
    <button type="button" aria-label={`Shuffle ${title}`} disabled={disabled} onClick={onShuffle}
      className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40">
      <Shuffle className="size-5" aria-hidden />
    </button>
    {children}
  </div>;
}

/** The find-in-list box above a playlist's songs. */
export function TrackSearch({ label, value, onChange }: { label: string; value: string; onChange: (value: string) => void }) {
  return <div className="relative min-w-0 max-w-md flex-1 basis-60">
    <Search className="pointer-events-none absolute left-3.5 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
    <input type="search" value={value} onChange={(event) => onChange(event.target.value)} aria-label={label} placeholder={label} maxLength={200}
      className="h-11 w-full rounded-full bg-elevated pl-10 pr-10 text-sm text-fg placeholder:text-muted focus-visible:outline-2 focus-visible:outline-mint [&::-webkit-search-cancel-button]:hidden" />
    {value && <button type="button" aria-label="Clear search" onClick={() => onChange("")}
      className="absolute right-1.5 top-1/2 grid size-8 -translate-y-1/2 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint"><X className="size-4" aria-hidden /></button>}
  </div>;
}

/** A row's number, which turns into Play under the pointer, as on every list of songs. */
export function RowNumber({ number, current }: { number: number; current?: boolean }) {
  return <>
    <span className={`col-start-1 row-start-1 tabular-nums group-hover:invisible group-focus-within:invisible ${current ? "text-mint" : ""}`}>{number}</span>
    <Play className="invisible col-start-1 row-start-1 size-4 fill-current group-hover:visible group-focus-within:visible" aria-hidden />
  </>;
}

export function PlaylistTrackList({
  children,
  label = "Playlist tracks",
  start = 1,
  className = "",
}: {
  children: ReactNode;
  label?: string;
  start?: number;
  className?: string;
}) {
  return <ol aria-label={label} start={start} className={`playlist-track-list ${className}`}>{children}</ol>;
}

export function PlaylistTrackRow({
  item,
  title,
  subtitle,
  artworkUrl,
  cover = true,
  leading,
  rank,
  duration,
  details,
  actions,
  footer,
  artwork,
  artworkClassName = "",
  className = "",
  availability,
  menuOptions,
}: {
  item: PlayerItem | null;
  menuOptions?: TrackMenuOptions;
  title: ReactNode;
  subtitle?: ReactNode;
  artworkUrl?: string | null;
  artwork?: ReactNode;
  /** Off when every song has the cover shown above the list. */
  cover?: boolean;
  artworkClassName?: string;
  leading?: ReactNode;
  rank?: number;
  duration?: ReactNode;
  details?: ReactNode;
  actions?: ReactNode;
  footer?: ReactNode;
  className?: string;
  availability?: string;
}) {
  return (
    <MusicItem as="li" item={item} menuOptions={menuOptions} data-availability={availability} className={`playlist-track-row group ${cover ? "" : "playlist-track-row-plain"} ${className}`}>
      <span className="playlist-track-leading">{leading ?? (rank !== undefined ? rank : null)}</span>
      {cover && <div className={`playlist-track-art ${artworkClassName}`}>
        {artwork ?? <Artwork track={{ artworkUrl: artworkUrl ?? "" }} className="size-full rounded" />}
      </div>}
      <div className="playlist-track-content">
        <div className="min-w-0">
          <div className="truncate font-semibold">{title}</div>
          {subtitle && <div className="truncate text-sm text-muted">{subtitle}</div>}
        </div>
        {details && <div className="playlist-track-details">{details}</div>}
      </div>
      {duration && <div className="playlist-track-duration">{duration}</div>}
      {actions && <div className="playlist-track-actions">{actions}</div>}
      {footer && <div className="playlist-track-footer">{footer}</div>}
    </MusicItem>
  );
}

const safeStorage = () => { try { return window.localStorage; } catch { return null; } };
const playableStage = (stage: Stage) => stage === "ready" || stage === "analyzing";
/** Songs still being acquired (not playable yet, not failed). */
export const isImporting = (track: Pick<TrackView, "stage">) => !playableStage(track.stage) && track.stage !== "failed";

function ImportRing({ progress }: { progress: number }) {
  const circumference = 2 * Math.PI * 8, known = progress > 0;
  return <svg viewBox="0 0 20 20" aria-hidden="true" className={`size-5 -rotate-90 ${known ? "" : "animate-spin motion-reduce:animate-none"}`}>
    <circle cx="10" cy="10" r="8" fill="none" stroke="currentColor" strokeOpacity=".25" strokeWidth="2.5" />
    <circle cx="10" cy="10" r="8" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" className="text-mint"
      strokeDasharray={circumference} strokeDashoffset={circumference * (1 - (known ? Math.min(1, progress / 100) : .25))} />
  </svg>;
}

/**
 * Entry identities, rather than track identities, keep intentional playlist duplicates distinct.
 * Songs that are still being acquired show live progress; pressing play moves them to the front of the
 * download queue and starts playback as soon as they are ready.
 */
export function MusicTrackList({ entries, actions, playAsQueue = false, collection, hearts = false, menuOptions, label, importFilter, unloadedImporting = 0, searchLabel, toolbar, onSearching, loadingMore = false, rowClass, onReorder }: {
  entries: { key: string; track: TrackView; reason?: string }[];
  actions?: (key: string, track: TrackView, index: number) => React.ReactNode;
  playAsQueue?: boolean;
  collection?: PlayerCollection;
  /** Shows the shared Like heart on every row. */
  hearts?: boolean;
  /** Extra song-menu actions for a row (right-click, Shift+F10 and "⋯"), e.g. "Remove from this playlist". */
  menuOptions?: (key: string, track: TrackView, index: number) => TrackMenuOptions | undefined;
  label?: string;
  /** Adds a show/hide control for songs still being acquired; the choice is remembered under this storage key. */
  importFilter?: string;
  /** Adds a find-in-list box (title, artist or album) with this accessible label. */
  searchLabel?: string;
  /** Controls that share a row with the find-in-list box and wrap it below them when space runs out. */
  toolbar?: React.ReactNode;
  /** Reports whether a search is active so the parent can load every page. */
  onSearching?: (active: boolean) => void;
  /** More pages are still loading, so search results may be incomplete. */
  loadingMore?: boolean;
  /** Importing songs on pages that haven't loaded yet, so the count covers the whole collection. */
  unloadedImporting?: number;
  /** Extra classes for a row, e.g. to set suggested songs apart. */
  rowClass?: (key: string) => string | undefined;
  /** Adds drag handles while the whole list shows; resolve to false, or throw, to put the song back. */
  onReorder?: (key: string, landing: Landing) => unknown;
}) {
  const player = usePlayer();
  const [live, setLive] = useState<Record<string, { stage: Stage; progress: number }>>({});
  const [waiting, setWaiting] = useState<string | null>(null);
  const ids = useMemo(() => new Set(entries.map((entry) => entry.track.id)), [entries]);
  useOptionalRealtime((event) => {
    if (event.type !== "track" || !ids.has(event.data.id)) return;
    const { id, stage, progress } = event.data;
    setLive((current) => current[id]?.stage === stage && current[id]?.progress === progress ? current : { ...current, [id]: { stage, progress } });
  });
  const keys = useMemo(() => entries.map((entry) => entry.key), [entries]);
  const { order, handle } = useReorder(keys, (key, landing) => onReorder?.(key, landing));
  const merged = useMemo(() => {
    const byKey = new Map(entries.map((entry) => [entry.key, entry]));
    return order.map((key) => {
      const entry = byKey.get(key)!, update = live[entry.track.id];
      return update ? { ...entry, track: { ...entry.track, stage: update.stage, progress: update.progress } } : entry;
    });
  }, [entries, order, live]);
  const [hidden, setHiddenState] = useState(() => !!importFilter && safeStorage()?.getItem(importFilter) === "hidden");
  const setHidden = (value: boolean) => {
    setHiddenState(value);
    if (importFilter) try { safeStorage()?.setItem(importFilter, value ? "hidden" : "shown"); } catch { /* the choice just isn't remembered */ }
  };
  const importingCount = merged.filter((entry) => isImporting(entry.track)).length + unloadedImporting;
  const hideImporting = !!importFilter && hidden;
  const [query, setQuery] = useState("");
  const terms = query.toLowerCase().normalize("NFKD").replace(/\p{M}/gu, "").split(/\s+/).filter(Boolean);
  const matches = (track: TrackView) => {
    const haystack = `${track.title} ${track.artist ?? ""} ${track.album ?? ""}`.toLowerCase().normalize("NFKD").replace(/\p{M}/gu, "");
    return terms.every((term) => haystack.includes(term));
  };
  const shown = hideImporting ? merged.filter((entry) => !isImporting(entry.track)) : merged;
  const originalIndex = new Map(merged.map((entry, index) => [entry.key, index]));
  const visible = terms.length ? shown.filter((entry) => matches(entry.track)) : shown;
  const playableEntries = visible.filter((e) => playableStage(e.track.stage));
  const start = (key: string) => {
    const track = visible.find((e) => e.key === key)?.track;
    if (!track) return;
    void player?.command(collection ? { action: "collection", collection, id: track.id, occurrenceId: key, shuffle: false } : playAsQueue ? { action: "items", items: playableEntries.map((e) => ({
      ...trackPlayerItem(e.track), occurrenceId: e.key,
    })), index: playableEntries.findIndex((e) => e.key === key) } : { action: "play", item: trackPlayerItem(track) });
  };
  const fired = useRef<string | null>(null);
  const startRef = useRef(start);
  useEffect(() => { startRef.current = start; });
  useEffect(() => {
    if (!waiting) return;
    const entry = merged.find((e) => e.key === waiting);
    if (entry && playableStage(entry.track.stage) && fired.current !== waiting) { fired.current = waiting; startRef.current(waiting); }
  }, [waiting, merged]);
  const prioritize = (key: string, track: TrackView) => {
    fired.current = null;
    setWaiting(key);
    void prioritizeSong(track.id);
  };
  return <div className={importFilter ? "pt-5" : undefined}>
    {(searchLabel || toolbar) && <div className="mb-4 flex flex-wrap items-center gap-x-4 gap-y-3">
    {toolbar}
    {searchLabel && <TrackSearch label={searchLabel} value={query} onChange={(value) => { setQuery(value); onSearching?.(value.trim().length > 0); }} />}
    </div>}
    {importFilter && (importingCount > 0 || hidden) && <div className="mb-4 flex flex-wrap items-center gap-x-4 gap-y-2 rounded-2xl border border-line/50 bg-surface/60 px-4 py-3">
      <span className="grid size-8 shrink-0 place-items-center rounded-full bg-mint/15 text-mint">{hidden ? <EyeOff className="size-4" aria-hidden /> : <ImportRing progress={0} />}</span>
      <div className="min-w-0 flex-1" role="status" aria-live="polite">
        <p className="text-sm font-semibold">{hidden ? `${importingCount} ${importingCount === 1 ? "song" : "songs"} still importing, hidden` : `${importingCount} ${importingCount === 1 ? "song" : "songs"} importing`}</p>
        <p className="text-xs text-muted">{hidden ? "They’ll appear here as soon as they’re ready." : "Press play on one to move it to the front of the line."}</p>
      </div>
      <button type="button" role="switch" aria-checked={!hidden} onClick={() => setHidden(!hidden)}
        className="inline-flex min-h-10 items-center gap-2.5 rounded-full bg-elevated py-1 pl-4 pr-1.5 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">
        {hidden ? "Show" : "Hide"} importing
        <span className={`relative h-6 w-10 rounded-full transition-colors ${hidden ? "bg-line" : "bg-mint"}`} aria-hidden>
          <span className={`absolute left-0.5 top-0.5 size-5 rounded-full bg-white shadow transition-transform motion-reduce:transition-none ${hidden ? "" : "translate-x-4"}`} />
        </span>
      </button>
    </div>}
    {terms.length > 0 && !visible.length && <p role="status" className="py-6 text-muted">{loadingMore ? "Searching…" : `No songs match “${query.trim()}”.`}</p>}
    <PlaylistTrackList label={label}>{visible.map(({ key, track, reason }, index) => {
    const item = trackPlayerItem(track), playable = playableStage(track.stage), importing = isImporting(track), failed = track.stage === "failed";
    const preparing = waiting === key && importing;
    const press = () => playable ? start(key) : importing ? prioritize(key, track) : undefined;
    const options = menuOptions?.(key, track, originalIndex.get(key) ?? index);
    return <PlaylistTrackRow key={key} item={playable ? item : null} menuOptions={options} className={clsx(rowClass?.(key), failed && "opacity-50")}
      availability={importing ? "importing" : failed ? "failed" : undefined}
      leading={<button className={`grid size-10 place-items-center rounded-full hover:bg-elevated hover:text-mint disabled:opacity-40 ${importing ? "text-fg" : "text-muted"}`}
        disabled={!player?.ready || failed} aria-busy={importing || undefined}
        aria-label={importing ? (preparing ? `${track.title} will play as soon as it is ready` : `Play ${track.title} when it is ready`) : failed ? `${track.title} isn’t available` : `Play ${track.title}`}
        title={importing ? preparing ? "Plays in a moment" : `Play ${track.title}` : failed ? "Not available" : undefined}
        onClick={press}>
        {importing ? <ImportRing progress={track.progress} /> : <RowNumber number={(originalIndex.get(key) ?? index) + 1} current={player?.state.track?.id === track.id} />}</button>}
      artworkUrl={track.artworkUrl}
      title={<button disabled={!player?.ready || failed} onClick={press}
        className={`block max-w-full truncate text-left font-semibold hover:underline disabled:opacity-50 ${importing ? "text-fg/80" : ""}`}>{track.title}</button>}
      subtitle={<><ArtistLink item={item} />{preparing && <span className="text-mint"> · Plays in a moment</span>}</>}
      duration={<span>{formatDuration(track.durationSec)}</span>}
      details={reason && <p>{reason}</p>}
      actions={<>{hearts && <LikeButton target={{ trackId: track.id }} title={track.title} />}
        <TrackMenuButton item={item} options={options} />{actions?.(key, track, originalIndex.get(key) ?? index)}
        {onReorder && visible.length === merged.length && merged.length > 1 && handle(key, track.title)}</>}
    />;
  })}</PlaylistTrackList>
  </div>;
}
