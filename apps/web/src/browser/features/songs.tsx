import clsx from "clsx";
import { MoreHorizontal, Play } from "lucide-react";
import type { SongRef } from "@mint/client/feature-ui";
import { Artwork } from "@/components/artwork";
import { LikeButton } from "@/components/app/like-button";
import { ArtistLink } from "@/components/app/music-links";
import { MusicItem } from "@/components/app/music-item";
import { usePlayer } from "@/components/app/player";
import { ExplicitMark } from "@/components/ui/primitives";
import { formatDuration } from "@/lib/format";
import { SongRow } from "../song-row";
import { refItem, refSong, usePress } from "./surface";

const round = "grid size-11 shrink-0 place-items-center rounded-full text-muted transition-colors hover:text-fg focus-visible:outline-2 focus-visible:outline-mint";

/** A song of the library, drawn as Mint's other song rows are. */
function TrackRow({ songs, index, at, numbered }: { songs: SongRef[]; index: number; at: string; numbered?: boolean }) {
  const { track, note } = songs[index]!, item = refItem(songs[index]!)!, player = usePlayer();
  const { busy, press } = usePress(`${at}:${index}`, { do: "play", songs, at: index });
  const current = player?.state.track?.id === track!.id, disabled = !player?.ready;
  return <MusicItem as="li" item={item} onClick={(event) => { if (!disabled && !(event.target as Element).closest("button,a")) press(); }}
    className={clsx("group flex min-h-14 cursor-pointer items-center gap-3 rounded-control px-2 py-1.5 hover:bg-hover focus-within:bg-hover", disabled && "opacity-50")}>
    <button type="button" onClick={press} disabled={disabled} aria-busy={busy || undefined} aria-label={`Play ${track!.title}`}
      className={clsx("relative grid shrink-0 place-items-center overflow-hidden rounded focus-visible:outline-2 focus-visible:outline-mint disabled:cursor-not-allowed", numbered ? "h-11 w-8" : "size-12")}>
      {numbered ? <span className={clsx("text-sm tabular-nums group-hover:invisible group-focus-within:invisible", current ? "text-mint" : "text-muted")}>{index + 1}</span> : <Artwork track={{ artworkUrl: track!.thumb ?? "" }} className="size-12 rounded" />}
      <span className={clsx("absolute inset-0 grid place-items-center opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 motion-reduce:transition-none", !numbered && "bg-bg/50")}><Play className="size-4 fill-current text-fg" aria-hidden /></span>
    </button>
    <div className="min-w-0 flex-1">
      <p className={clsx("truncate font-semibold", current && "text-mint")}>{track!.title}</p>
      {(note || track!.artist || track!.explicit) && <p className="truncate text-sm text-muted">{note && `${note}${track!.artist ? " · " : ""}`}{track!.artist ? <ArtistLink item={item} /> : track!.explicit && <ExplicitMark />}</p>}
    </div>
    {track!.seconds ? <span className="hidden text-sm tabular-nums text-muted sm:inline">{formatDuration(track!.seconds)}</span> : null}
    <LikeButton target={{ trackId: track!.id }} title={track!.title} size="sm" className="song-row-like" />
    <button type="button" aria-label={`More options for ${track!.title}`} aria-haspopup="menu" className={round} onClick={(event) => {
      const rect = event.currentTarget.getBoundingClientRect(); player?.menu(item, { x: rect.x, y: rect.bottom }, event.currentTarget);
    }}><MoreHorizontal className="size-4" aria-hidden /></button>
  </MusicItem>;
}

/** Songs of a page: those in the library and those a plugin has look and work the same. */
export function FeatureSongs({ title, songs, numbered, at }: { title?: string; songs: SongRef[]; numbered?: boolean; at: string }) {
  const found = songs.flatMap((ref) => ref.found ? [refSong(ref)!] : []);
  let next = 0;
  return <ol aria-label={title ?? "Songs"} className="-mx-2">{songs.map((ref, index) => {
    if (ref.track) return <TrackRow key={`${ref.track.id}:${index}`} songs={songs} index={index} at={at} numbered={numbered} />;
    const place = next++;
    return <SongRow key={`${ref.found!.provider_id}:${index}`} songs={found} index={place} number={index + 1} cover={!numbered} note={ref.note} context={{ query: ref.found!.title.slice(0, 100) }} />;
  })}</ol>;
}
