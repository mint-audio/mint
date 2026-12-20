import { useState } from "react";
import type { Client, Route, ScreenProps, Track } from "../../types";
import { loadPages, mergePages, music, playlistPath } from "../library/data";
import type { Tile } from "./data";

// Home's suggestions come as ytArtist and ytAlbum; the artist and album pages open those ids too.
const pages: Record<Tile["kind"], Route["kind"]> = {
  liked: "likes", playlist: "playlist", album: "album", artist: "artist", ytAlbum: "album", ytArtist: "artist",
};

/** Ids of the catalog and of plugins, whose pages play instead of their covers. */
const elsewhere = /^(MPRE|MPLA|UC)/;

export function tileRoute(tile: Pick<Tile, "kind" | "id" | "title">): Route {
  return { kind: elsewhere.test(tile.id) && tile.kind === "playlist" ? "album" : pages[tile.kind], id: tile.id, title: tile.kind === "liked" ? "Liked Songs" : tile.title };
}

/** Songs a library tile plays: Liked Songs, a playlist, or a library album or artist. Catalog tiles return null. */
export async function tileTracks(client: Client, tile: Pick<Tile, "kind" | "id">): Promise<Track[] | null> {
  if (elsewhere.test(tile.id)) return null;
  if (tile.kind === "liked" || tile.kind === "playlist") {
    const path = tile.kind === "liked" ? `${music}/likes` : playlistPath(tile.id);
    // If the rest can't load, as with a partly cached list offline, play the first page.
    const page = await loadPages(client, path).then(mergePages).catch(async () => mergePages(await loadPages(client, path, 0, 0)));
    return page.rows.filter(row => row.playable).map(row => row.track);
  }
  if (tile.kind === "album" || tile.kind === "artist") {
    const page = await client.request<{ items: Track[] }>(
      `/api/player/catalog?kind=${tile.kind}&id=${encodeURIComponent(tile.id)}&size=500&type=track`);
    return page.items;
  }
  return null;
}

/** Play a library tile from its cover, with a spinner while its songs load. */
export function useTilePlay(screen: ScreenProps) {
  const [pending, setPending] = useState<string>();
  const playable = (tile: Tile) => !elsewhere.test(tile.id);
  const play = async (tile: Tile) => {
    const key = `${tile.kind}:${tile.id}`;
    setPending(key);
    try {
      const tracks = await tileTracks(screen.client, tile);
      if (tracks?.length) screen.player.play(tracks);
      else screen.notify(`Nothing in “${tile.title}” is ready to play yet.`);
    } catch { screen.notify(`Couldn’t play “${tile.title}”. Try again.`); }
    finally { setPending(undefined); }
  };
  return { playable, play, pending: (tile: Tile) => pending === `${tile.kind}:${tile.id}` };
}

/** Where a Home shelf's "Show all" goes, as the web's shelfHref. */
export function shelfRoute(id: string): Route | null {
  if (id === "jump-back-in") return { kind: "history", title: "Listening history" };
  if (id === "recently-added" || id === "top-artists") return { kind: "library" };
  if (id === "liked-recent") return { kind: "likes", title: "Liked Songs" };
  const artist = /^(?:more-like|new-from|popular)-((?:MPLA)?UC[A-Za-z0-9_-]{1,124})$/.exec(id)?.[1];
  return artist ? { kind: "artist", id: artist, title: "Artist" } : null;
}
