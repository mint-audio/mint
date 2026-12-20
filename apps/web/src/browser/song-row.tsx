import clsx from "clsx";
import { Check, Loader2, MoreHorizontal, Play, Plus, RotateCcw } from "lucide-react";
import { Artwork } from "@/components/artwork";
import { AlsoMark, ExplicitMark } from "@/components/ui/primitives";
import { usePlayer, type TrackMenuOptions } from "@/components/app/player";
import { LikeButton } from "@/components/app/like-button";
import type { LikeTarget } from "@/components/app/likes-store";
import type { PlayerItem } from "@/lib/player-protocol";
import { formatDuration } from "@/lib/format";
import type { Origin } from "@mint/client/plugins";
import type { Also } from "@mint/client/plugin-links";
import { songPath } from "@mint/client/links";
import { artistPlayerId } from "@/lib/player-protocol";
import { ArtistLinks } from "@/components/app/music-links";
import type { SongContext } from "./catalog-api";
import { songStatus, type ImportSong } from "./import-store";
import { useImports, useImportStore } from "./imports";

export type SongRowSong = ImportSong & {
  artist?: string | null; album?: string | null; thumbnail_url?: string | null; duration_seconds?: number | null; explicit?: boolean;
  /** Catalog browse IDs (`UC…` artist, `MPRE…` album) for "Go to artist/album" when known. */
  artistId?: string | null; albumId?: string | null;
  /** All credited artists' catalog IDs, in credit order, so each name can link to its own page. */
  artistIds?: readonly string[];
  /** Where a plugin has it from. */
  origin?: Origin | null;
  /** Other sources that have it. */
  also?: readonly Also[];
};

type SongState = ReturnType<typeof useSongState>;

/** Like target for a catalog song: its library track once linked, otherwise added first and then liked. */
export function songLikeTarget(song: SongRowSong, context: SongContext, state: Pick<SongState, "store" | "entry" | "linked" | "status">): LikeTarget | null {
  const { store, entry, linked, status } = state;
  if (!store || !song.videoId || status === "unavailable") return null;
  if (linked && entry?.trackId) return { trackId: entry.trackId };
  return { key: `yt:${song.videoId}`, resolve: () => store.ensureTrack(song, context) };
}

/** Menu item and options for the shared song menu; actions add the song first when it isn't in the library. */
export function songMenu(song: SongRowSong, context: SongContext, state: Pick<SongState, "store" | "entry" | "linked">): { item: PlayerItem; options: TrackMenuOptions } | null {
  const { store, entry, linked } = state;
  if (!store || !song.videoId) return null;
  const artistId = song.artistId ?? song.artistIds?.[0];
  const options: TrackMenuOptions = {
    shareHref: songPath({ id: entry?.trackId ?? song.library?.trackId, videoId: song.videoId, title: song.title, artist: song.artist ?? undefined,
      albumId: song.albumId ?? ("albumId" in context ? context.albumId : null) }),
    artistHref: artistId ? `/app/artist/${encodeURIComponent(artistId)}` : undefined,
    albumHref: song.albumId ? `/app/album/${encodeURIComponent(song.albumId)}` : undefined,
    albumId: song.albumId ?? ("albumId" in context ? context.albumId : undefined),
    origin: song.origin, also: song.also,
  };
  if (linked && entry?.playable) return { item: entry.playable, options };
  return {
    item: { id: `yt:${song.videoId}`, type: "track", title: song.title, artist: song.artist ?? undefined, album: song.album ?? undefined,
      thumb: song.thumbnail_url ?? undefined, explicit: song.explicit },
    options: { ...options, likeKey: `yt:${song.videoId}`, resolve: () => store.ensurePlayable(song, context), trackId: () => store.ensureTrack(song, context) },
  };
}

const quietButton = "grid size-11 shrink-0 place-items-center rounded-full text-muted transition-colors hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40";

/** Determinate ring while progress is known; an indeterminate arc otherwise. */
export function ProgressRing({ progress, className }: { progress: number; className?: string }) {
  const circumference = 2 * Math.PI * 8;
  const known = progress > 0;
  return <svg viewBox="0 0 20 20" aria-hidden="true" className={clsx("size-4 -rotate-90", !known && "animate-spin motion-reduce:animate-none", className)}>
    <circle cx="10" cy="10" r="8" fill="none" stroke="currentColor" strokeOpacity=".25" strokeWidth="2.5" />
    <circle cx="10" cy="10" r="8" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" className="text-mint"
      strokeDasharray={circumference} strokeDashoffset={circumference * (1 - (known ? Math.min(1, progress) : 0.25))} />
  </svg>;
}

export function useSongState(song: ImportSong) {
  const store = useImportStore();
  const snapshot = useImports();
  const entry = song.videoId ? snapshot.entries[song.videoId] : undefined;
  const status = store ? songStatus(song, entry) : "unavailable";
  return { store, entry, status, pending: !!song.videoId && snapshot.pendingPlay === song.videoId,
    linked: !!song.videoId && snapshot.linked.has(song.videoId) };
}

/** Quiet add-to-library control: plus → progress ring → check, or a retry icon after a failure. */
export function SongAddButton({ song, context }: { song: SongRowSong; context: SongContext }) {
  const { store, entry, status, linked } = useSongState(song);
  if (status === "unavailable") return <span className="size-11 shrink-0" aria-hidden="true" />;
  if (status === "ready" || status === "preparing") {
    const check = <span className="grid size-4 place-items-center rounded-full bg-mint text-mint-ink"><Check className="size-3" strokeWidth={3} aria-hidden /></span>;
    // Listed library state may come from someone else's import; clicking links it to this member (idempotent).
    return linked ? <span role="img" aria-label={`${song.title} is in your library`} title="In your library"
      className="grid size-11 shrink-0 place-items-center">{check}</span>
      : <button type="button" aria-label={`${song.title} is in your library`} title="In your library"
        onClick={() => void store?.add(song, context)} className={quietButton}>{check}</button>;
  }
  if (status === "importing") {
    const percent = Math.round((entry?.progress ?? 0) * 100);
    return <span role="progressbar" aria-label={`Adding ${song.title}`} aria-valuemin={0} aria-valuemax={100}
      aria-valuenow={percent || undefined} title="Adding to library"
      className="grid size-11 shrink-0 place-items-center text-muted"><ProgressRing progress={entry?.progress ?? 0} /></span>;
  }
  if (status === "failed") return <button type="button" aria-label={`Retry adding ${song.title}`} title="Try again"
    onClick={() => void store?.add(song, context)} className={clsx(quietButton, "text-warn hover:text-fg")}>
    <RotateCcw className="size-4" aria-hidden />
  </button>;
  return <button type="button" aria-label={`Add ${song.title} to library`} title="Add to library"
    onClick={() => void store?.add(song, context)} className={quietButton}>
    <Plus className="size-4 rounded-full ring-[1.5px] ring-current" strokeWidth={2.5} aria-hidden />
  </button>;
}

/** Big round Play used by top results: plays now, or adds the song and plays it when ready. */
export function SongPlayButton({ songs, index, context, className, onPlay }: {
  songs: SongRowSong[]; index: number; context: SongContext; className?: string; onPlay?: () => void;
}) {
  const song = songs[index]!;
  const { store, status, pending } = useSongState(song);
  const player = usePlayer();
  const unavailable = status === "unavailable";
  return <button type="button" aria-label={pending ? `Preparing ${song.title}` : `Play ${song.title}`} aria-busy={pending || undefined}
    title={unavailable ? "Not available" : undefined} disabled={unavailable || !player?.ready}
    onClick={() => { onPlay?.(); store?.play(songs, index, context); }}
    className={clsx("grid size-12 place-items-center rounded-full bg-mint text-mint-ink shadow-floating transition hover:scale-105 hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:cursor-not-allowed disabled:opacity-40", className)}>
    {pending ? <Loader2 className="size-5 animate-spin motion-reduce:animate-none" aria-hidden /> : <Play className="size-5 fill-current" aria-hidden />}
  </button>;
}

/**
 * One catalog song, identical in search, artist and album pages. Playing a song that isn't in the library
 * yet adds it and starts playback once it's ready; the trailing control adds without playing.
 */
export function SongRow({ songs, index, context, number, cover = true, showAlbum = false, note, onPlay }: {
  songs: SongRowSong[]; index: number; context: SongContext; number?: number | null; cover?: boolean; showAlbum?: boolean; /** Shown before the artist. */ note?: string; onPlay?: () => void;
}) {
  const song = songs[index]!;
  const { store, entry, status, pending, linked } = useSongState(song);
  const player = usePlayer();
  const unavailable = status === "unavailable";
  const current = !!entry?.playable && player?.state.track?.id === entry.playable.id;
  const disabled = unavailable || !player?.ready;
  const play = () => { if (!disabled) { onPlay?.(); store?.play(songs, index, context); } };
  const like = songLikeTarget(song, context, { store, entry, linked, status });
  const menu = unavailable ? null : songMenu(song, context, { store, entry, linked });
  const openMenu = (point: { x: number; y: number }, returnTo: HTMLElement) => {
    if (menu && player) player.menu(menu.item, point, returnTo, menu.options);
  };
  return <li title={unavailable ? "Not available" : undefined}
    onClick={(event) => { if (!(event.target as Element).closest("button,a")) play(); }}
    onContextMenu={(event) => {
      if (!menu || !player) return;
      event.preventDefault();
      openMenu({ x: event.clientX, y: event.clientY }, event.currentTarget.querySelector<HTMLElement>("button") ?? event.currentTarget);
    }}
    onKeyDown={(event) => {
      if (!menu || !(event.key === "ContextMenu" || event.shiftKey && event.key === "F10")) return;
      event.preventDefault();
      const rect = event.currentTarget.getBoundingClientRect();
      openMenu({ x: rect.left + 24, y: rect.bottom }, event.target as HTMLElement);
    }}
    className={clsx("group flex min-h-14 items-center gap-3 rounded-control px-2 py-1.5 focus-within:bg-hover", unavailable ? "opacity-50" : "cursor-pointer hover:bg-hover")}>
    <button type="button" onClick={play} disabled={disabled} aria-busy={pending || undefined}
      aria-label={unavailable ? `${song.title} is not available` : pending ? `Preparing ${song.title}` : `Play ${song.title}`}
      className={clsx("relative grid shrink-0 place-items-center overflow-hidden rounded focus-visible:outline-2 focus-visible:outline-mint disabled:cursor-not-allowed",
        cover ? "size-12" : "h-11 w-8")}>
      {cover ? <Artwork track={{ artworkUrl: song.thumbnail_url ?? "" }} className="size-12 rounded" />
        : <span className={clsx("text-sm tabular-nums", current ? "text-mint" : "text-muted", !unavailable && !pending && "group-hover:invisible group-focus-within:invisible")}>{number ?? index + 1}</span>}
      {pending ? <span className={clsx("absolute inset-0 grid place-items-center", cover && "bg-bg/60")}>
        <Loader2 className="size-5 animate-spin text-fg motion-reduce:animate-none" aria-hidden /></span>
        : !unavailable && <span className={clsx("absolute inset-0 grid place-items-center opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100", cover && "bg-bg/50")}>
          <Play className="size-4 fill-current text-fg" aria-hidden /></span>}
    </button>
    <div className="min-w-0 flex-1">
      <p className={clsx("truncate font-semibold", current && "text-mint")}>{song.title}</p>
      {(note || song.artist || song.explicit || song.also?.length || (showAlbum && song.album)) && <p className="truncate text-sm text-muted">
        {note && `${note}${song.artist ? " · " : ""}`}{song.explicit && <ExplicitMark />}<AlsoMark also={song.also} />{song.artist && <ArtistLinks artist={song.artist} artistIds={song.artistIds ?? (song.artistId ? [song.artistId] : [])}
          hrefFor={(name, id) => id ? `/app/artist/${encodeURIComponent(id)}` : `/app/library/artists/${encodeURIComponent(artistPlayerId(name))}?type=album`} />}
        {song.artist && showAlbum && song.album ? " · " : null}{showAlbum ? song.album : null}</p>}
    </div>
    {song.duration_seconds ? <span className="hidden text-sm tabular-nums text-muted sm:inline">{formatDuration(song.duration_seconds)}</span> : null}
    {like ? <LikeButton target={like} title={song.title} size="sm" className="song-row-like" /> : <span className="size-9 shrink-0" aria-hidden="true" />}
    <SongAddButton song={song} context={context} />
    {menu && player ? <button type="button" aria-label={`More options for ${song.title}`} aria-haspopup="menu"
      onClick={(event) => { const rect = event.currentTarget.getBoundingClientRect(); openMenu({ x: rect.x, y: rect.bottom }, event.currentTarget); }}
      className={quietButton}><MoreHorizontal className="size-4" aria-hidden /></button>
      : <span className="size-11 shrink-0" aria-hidden="true" />}
  </li>;
}

/** A quiet "Adding n songs…" pill shown only while imports are in flight. */
export function ImportActivity({ compact = false }: { compact?: boolean }) {
  const { active } = useImports();
  return <span role="status" className="inline-flex">
    {active > 0 && <span title={compact ? `Adding ${active} ${active === 1 ? "song" : "songs"}…` : undefined}
      className={compact ? "inline-flex size-6 items-center justify-center text-muted" : "inline-flex min-h-8 items-center gap-2 rounded-full bg-elevated px-3 text-xs font-semibold text-muted"}>
      <ProgressRing progress={0} className="size-3.5" />
      <span className={compact ? "sr-only" : undefined}>Adding {active} {active === 1 ? "song" : "songs"}…</span>
    </span>}
  </span>;
}
