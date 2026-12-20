import type { CollectionList } from "@mint/client";
import { coverUrls, pinnedIn, timeMs, type LibraryEntry, type LibraryFilter } from "@mint/client/library";
import { albumPath, artistPath, stationLink } from "@mint/client/links";
import { roleLabel } from "@mint/client/playlists";
import { stationKind, type Cover, type Station } from "@mint/client/stations";
import type { SavedAlbum } from "./album-saves";
import type { FollowedArtist } from "./artist-follows";
import { blendPath, blendSubtitle, type BlendMember, type BlendSummary } from "./blend-state";

type Playlist = CollectionList["collections"][number];
export type RailEntry = LibraryEntry & {
  key: string; id: string; href: string; artworkUrl: string | null;
  /** Generated cover, for stations. */ cover?: Cover;
  /** A playlist's cover. */ covers?: string[]; playlist?: Playlist;
  /** Blend members, for the two-avatar cover. */ members?: readonly BlendMember[];
};

/** Everything in Your Library as one list, for the sidebar and the library page. */
export function libraryEntries({ playlists, pins, blends, albums, stations, artists }: {
  playlists: readonly Playlist[]; pins: CollectionList["pins"]; blends: readonly BlendSummary[];
  albums: readonly SavedAlbum[]; stations: readonly Station[]; artists: readonly FollowedArtist[];
}): RailEntry[] {
  const pinned = pinnedIn(pins);
  return [
    ...playlists.map((playlist): RailEntry => ({
      key: `p:${playlist.id}`, id: playlist.id, kind: "playlist", title: playlist.title, subtitle: playlist.rules ? "Smart playlist" : roleLabel(playlist.role),
      href: `/app/collection/${encodeURIComponent(playlist.id)}`, artworkUrl: null, covers: coverUrls(playlist), playlist, pinned: Boolean(playlist.pinned), at: timeMs(playlist.updatedAt),
    })),
    ...blends.map((blend): RailEntry => ({
      key: `b:${blend.id}`, id: blend.id, kind: "blend", title: blend.name, subtitle: blendSubtitle(blend), href: blendPath(blend.id), artworkUrl: null,
      members: blend.members, pinned: pinned("blend", blend.id), at: timeMs(blend.updatedAt ?? blend.refreshedAt),
    })),
    ...albums.map((album): RailEntry => ({
      key: `a:${album.id}`, id: album.id, kind: "album", title: album.title, subtitle: `Album · ${album.artist}`, href: albumPath(album.id),
      artworkUrl: album.artworkUrl, pinned: pinned("album", album.id), at: timeMs(album.savedAt),
    })),
    ...stations.map((station): RailEntry => ({
      key: `s:${station.id}`, id: station.id, kind: "station", title: station.title, subtitle: `${stationKind(station)} · Mint`, href: stationLink(station.id),
      artworkUrl: null, cover: station.cover, pinned: pinned("station", station.id), at: timeMs(station.savedAt),
    })),
    ...artists.map((artist): RailEntry => ({
      key: `r:${artist.id}`, id: artist.id, kind: "artist", title: artist.name, subtitle: "Artist", href: artistPath(artist.id),
      artworkUrl: artist.thumbnailUrl, pinned: pinned("artist", artist.id), at: timeMs(artist.followedAt),
    })),
  ];
}

/** Blends and stations get a filter once there is one. */
export const libraryFilters = (entries: readonly RailEntry[]) => ([
  { id: "playlists", label: "Playlists" }, { id: "blends", label: "Blends" }, { id: "albums", label: "Albums" }, { id: "stations", label: "Stations" }, { id: "artists", label: "Artists" },
] satisfies { id: LibraryFilter; label: string }[]).filter(({ id }) => id !== "blends" && id !== "stations" || entries.some(({ kind }) => `${kind}s` === id));
