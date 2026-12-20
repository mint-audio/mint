import { ListMusic } from "lucide-react";
import type { LyricMatch } from "@mint/client/search";
import { coverUrls } from "@mint/client/library";
import Link from "@/browser/link";
import { Artwork, PlaylistCover } from "@/components/artwork";
import { formatDuration } from "@/lib/format";
import { MusicItem } from "./music-item";
import type { ProviderResult } from "./global-search";
import { TrackMenuButton } from "./player";

/** Library songs with the typed words in their lyrics; playing one starts at that line. */
export function LyricMatches({ matches, playDisabled, onPlay }: { matches: LyricMatch[]; playDisabled: boolean; onPlay: (match: LyricMatch) => void }) {
  if (!matches.length) return null;
  return <section aria-label="Lyrics" className="mt-8">
    <h2 className="mb-3 text-xl font-bold">Lyrics</h2>
    <ul>{matches.map((match) => <MusicItem as="li" item={match.item} key={match.item.id} className="group flex min-h-16 items-center gap-3 rounded-control px-2 py-2 hover:bg-hover focus-within:bg-hover">
      <Artwork track={{ artworkUrl: match.item.thumb ?? "" }} className="size-12 shrink-0 rounded" />
      <button type="button" disabled={playDisabled} onClick={() => onPlay(match)} className="min-w-0 flex-1 rounded text-left focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40">
        <span className="line-clamp-2 font-semibold">“{match.line}”</span>
        <span className="block truncate text-sm text-muted">{match.item.title}{match.item.artist ? ` · ${match.item.artist}` : ""}</span>
      </button>
      {match.positionMs !== null && <span className="text-xs tabular-nums text-muted">{formatDuration(match.positionMs / 1000)}</span>}
      <TrackMenuButton item={match.item} />
    </MusicItem>)}</ul>
  </section>;
}

export type NamedPlaylist = { id: string; title: string; artworkUrl: string | null; artworkUrls?: string[]; /** Somebody else's public one. */ ownerName?: string };
/** The listener's own playlists, public ones of others, then those of plugins. */
export function PlaylistMatches({ playlists, onOpen, found = [], onOpenFound }: {
  playlists: NamedPlaylist[]; onOpen: (playlist: NamedPlaylist) => void; found?: ProviderResult[]; onOpenFound?: (playlist: ProviderResult) => void;
}) {
  if (!playlists.length && !found.length) return null;
  return <section aria-label="Playlists" className="mt-8">
    <h2 className="mb-3 text-xl font-bold">Playlists</h2>
    <ul className="-mx-2 grid grid-cols-[repeat(auto-fill,minmax(9rem,1fr))] gap-2">{playlists.map((playlist) => <li key={playlist.id} className="rounded-lg p-2 transition hover:bg-hover">
      <Link href={`/app/collection/${encodeURIComponent(playlist.id)}`} onClick={() => onOpen(playlist)} className="block">
        <PlaylistCover urls={coverUrls(playlist)} icon={<ListMusic className="size-8" />} className="w-full rounded-lg shadow-floating" />
        <span className="mt-2 block truncate text-sm font-semibold">{playlist.title}</span>
        {playlist.ownerName && <span className="mt-0.5 block truncate text-xs text-muted">{playlist.ownerName}</span>}
      </Link>
    </li>)}
      {found.map((playlist) => <li key={playlist.id} className="rounded-lg p-2 transition hover:bg-hover">
        <button type="button" onClick={() => onOpenFound?.(playlist)} className="block w-full text-left">
          <PlaylistCover urls={playlist.thumbnail_url ? [playlist.thumbnail_url] : []} icon={<ListMusic className="size-8" />} className="w-full rounded-lg shadow-floating" />
          <span className="mt-2 block truncate text-sm font-semibold">{playlist.title}</span>
          <span className="mt-0.5 block truncate text-xs text-muted">{playlist.origin?.from}</span>
        </button>
      </li>)}</ul>
  </section>;
}
