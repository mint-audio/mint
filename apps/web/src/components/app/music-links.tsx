import React from "react";
import Link from "@/browser/link";
import { albumPlayerId, artistPlayerId, splitArtists, type PlayerItem } from "@/lib/player-protocol";
import { ExplicitMark } from "@/components/ui/primitives";

export { splitArtists };

/** One link per credited artist, like Spotify, so a song with several artists lets you pick whose page to open. */
export function ArtistLinks({ artist, artistIds = [], hrefFor }: { artist: string; artistIds?: readonly string[]; hrefFor: (name: string, id?: string) => string }) {
  const names = splitArtists(artist, artistIds);
  const ids = names.length === artistIds.length ? artistIds : [];
  return <>{names.map((name, index) => <React.Fragment key={`${name}:${index}`}>
    {index > 0 && ", "}
    <Link href={hrefFor(name, ids[index])} className="rounded-sm hover:text-fg hover:underline">{name}</Link>
  </React.Fragment>)}</>;
}

export function ArtistLink({ item }: { item: Pick<PlayerItem, "artist" | "artistId" | "explicit"> & { artistIds?: readonly string[] } }) {
  const mark = item.explicit ? <ExplicitMark /> : null;
  if (!item.artist) return mark;
  const href = (name: string, id?: string) => {
    const names = splitArtists(item.artist!, item.artistIds);
    // A lone artist keeps the track's own id; credited artists open their own page by name.
    const key = id ?? (names.length === 1 ? item.artistId ?? artistPlayerId(name) : artistPlayerId(name));
    return `/app/library/artists/${encodeURIComponent(key)}?type=album`;
  };
  return <>{mark}<ArtistLinks artist={item.artist} artistIds={item.artistIds} hrefFor={href} /></>;
}

export function AlbumLink({ item }: { item: Pick<PlayerItem, "artist" | "album" | "albumId"> }) {
  if (!item.album) return <>Single</>;
  if (!item.albumId && !item.artist) return <>{item.album}</>;
  return <Link href={`/app/library/albums/${encodeURIComponent(item.albumId ?? albumPlayerId(item.artist!, item.album))}?type=track`}
    className="rounded-sm hover:text-fg hover:underline">{item.album}</Link>;
}
