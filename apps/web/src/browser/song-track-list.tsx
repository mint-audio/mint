import { Loader2, MoreHorizontal } from "lucide-react";
import { useState } from "react";
import { LikeButton } from "@/components/app/like-button";
import { ArtistLinks } from "@/components/app/music-links";
import { PlaylistTrackList, PlaylistTrackRow, RowNumber, TrackSearch } from "@/components/app/music-track-list";
import { usePlayer } from "@/components/app/player";
import { formatDuration } from "@/lib/format";
import { useSharedSong } from "@/lib/share-link";
import { artistPlayerId } from "@/lib/player-protocol";
import { AlsoMark, ExplicitMark } from "@/components/ui/primitives";
import type { SongContext } from "./catalog-api";
import type { ContextSource } from "./import-store";
import { ProgressRing, songLikeTarget, songMenu, useSongState, type SongRowSong } from "./song-row";

const plain = (value: string) => value.toLowerCase().normalize("NFKD").replace(/\p{M}/gu, "");
export type SongTrack = { song: SongRowSong; context: SongContext; /** Not found in the catalog yet. */ pending?: boolean };

/** Catalog songs, for albums and stations, drawn exactly like a playlist's rows. Pressing one plays on through the rest. */
export function SongTrackList({ rows, label, context, album = false, search = true }: { rows: SongTrack[]; label: string; context: ContextSource; /** Every song has the same cover, so rows leave it out. */ album?: boolean;
  /** A search above the songs; a few songs apart need none. */ search?: boolean }) {
  const [query, setQuery] = useState("");
  const shared = useSharedSong(rows.length > 0);
  const terms = plain(query).split(/\s+/).filter(Boolean);
  const visible = terms.length ? rows.filter(({ song }) => { const text = plain(`${song.title} ${song.artist ?? ""} ${song.album ?? ""}`); return terms.every((term) => text.includes(term)); }) : rows;
  const songs = visible.map((row) => row.song);
  return <div>
    {search && <div className="mb-4"><TrackSearch label={album ? "Search in album" : "Search in playlist"} value={query} onChange={setQuery} /></div>}
    {terms.length > 0 && !visible.length && <p role="status" className="py-6 text-muted">No songs match “{query.trim()}”.</p>}
    <PlaylistTrackList label={label}>{visible.map((row, index) => <Row shared={shared} key={`${row.song.videoId ?? row.song.title}:${index}`} row={row} songs={songs} index={index} source={context} number={rows.indexOf(row) + 1} cover={!album} />)}</PlaylistTrackList>
  </div>;
}

function Row({ row: { song, context, pending: finding }, songs, index, source, number, cover, shared }: { shared: ReturnType<typeof useSharedSong>; row: SongTrack; songs: SongRowSong[]; index: number; source: ContextSource; number: number; cover: boolean }) {
  const { store, entry, status, pending, linked } = useSongState(song);
  const player = usePlayer();
  const unavailable = status === "unavailable";
  const current = !!entry?.playable && player?.state.track?.id === entry.playable.id;
  const disabled = unavailable || !player?.ready;
  const mark = shared(song.videoId, entry?.trackId, song.library?.trackId);
  const importing = linked && status === "importing";
  const play = () => { if (!disabled) store?.play(songs, index, source, true); };
  const like = songLikeTarget(song, context, { store, entry, linked, status });
  const menu = unavailable ? null : songMenu(song, context, { store, entry, linked });
  return <PlaylistTrackRow item={menu?.item ?? null} menuOptions={menu?.options} availability={importing ? "importing" : undefined}
    className={`${mark}${unavailable ? " opacity-50" : ""}`}
    leading={<button type="button" onClick={play} disabled={disabled} aria-busy={pending || importing || undefined} title={unavailable && !finding ? "Not available" : undefined}
      aria-label={finding ? `Finding ${song.title}` : unavailable ? `${song.title} is not available` : pending ? `Preparing ${song.title}` : `Play ${song.title}`}
      className={`grid size-10 place-items-center rounded-full hover:bg-elevated hover:text-mint ${current ? "text-mint" : "text-muted"}`}>
      {pending || finding ? <Loader2 className="size-4 animate-spin motion-reduce:animate-none" aria-hidden /> : importing ? <ProgressRing progress={entry?.progress ?? 0} className="size-5" /> : <RowNumber number={number} current={current} />}</button>}
    cover={cover} artworkUrl={song.thumbnail_url}
    title={<button type="button" disabled={disabled} onClick={play} className={`block max-w-full truncate text-left font-semibold hover:underline ${current ? "text-mint" : ""}`}>{song.title}</button>}
    subtitle={<>{song.explicit && <ExplicitMark />}<AlsoMark also={song.also} />{song.artist && <ArtistLinks artist={song.artist} artistIds={song.artistIds ?? []}
      hrefFor={(name, id) => id ? `/app/artist/${encodeURIComponent(id)}` : `/app/library/artists/${encodeURIComponent(artistPlayerId(name))}?type=album`} />}
      {pending && <span className="text-mint"> · Plays when ready</span>}</>}
    duration={song.duration_seconds ? <span>{formatDuration(song.duration_seconds)}</span> : undefined}
    actions={<>{like && <LikeButton target={like} title={song.title} />}
      {menu && player && <button type="button" aria-label={`More options for ${song.title}`} aria-haspopup="menu" onClick={(event) => {
        const rect = event.currentTarget.getBoundingClientRect(); player.menu(menu.item, { x: rect.x, y: rect.bottom }, event.currentTarget, menu.options);
      }} className="grid size-11 place-items-center rounded-full text-muted hover:bg-elevated hover:text-fg focus-visible:outline-2 focus-visible:outline-mint"><MoreHorizontal className="size-4" aria-hidden /></button>}</>} />;
}
