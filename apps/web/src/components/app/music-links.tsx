import React from "react";
import Link from "@/browser/link";
import { albumPlayerId, artistPlayerId, type PlayerItem } from "@/lib/player-protocol";
import { ExplicitMark } from "@/components/ui/primitives";

const joined = /,\s+|\s+&\s+|\s+(?:feat\.?|ft\.?|featuring|with)\s+/i;
const listJoined = /,\s+|\s+(?:feat\.?|ft\.?|featuring)\s+/i;

/**
 * Splits a credit line like "A, B & C" into artists. When catalog ids are known the split is trusted only if the counts
 * match (so "Simon & Garfunkel" stays whole); otherwise only list separators split, and "Tyler, The Creator" is kept together.
 */
export function splitArtists(artist: string, ids: readonly string[] = []): string[] {
  const whole = artist.trim();
  if (!whole) return [];
  const parts = whole.split(joined).map((part) => part.trim()).filter(Boolean);
  if (ids.length > 1 && parts.length === ids.length) return parts;
  if (ids.length > 0) return [whole];
  const merged: string[] = [];
  for (const part of whole.split(listJoined).map((value) => value.trim()).filter(Boolean)) {
    if (merged.length && /^the\s/i.test(part)) merged[merged.length - 1] += `, ${part}`;
    else merged.push(part);
  }
  return merged.length ? merged : [whole];
}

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
