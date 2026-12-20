"use client";
import { useEffect, useState } from "react";
import { describedArtistOf, savedSongId, songInfoPath } from "@mint/client/plugin-links";

const known = new Map<string, Promise<string | null>>();

/** The artist of the song that describes a saved song of a plugin, asked once per song; null for any other song. */
export function describedArtist(id: string, fetcher: typeof fetch = fetch): Promise<string | null> {
  if (!savedSongId(id)) return Promise.resolve(null);
  let answer = known.get(id);
  if (!answer) {
    answer = fetcher(songInfoPath(id), { cache: "no-store" }).then(async (response) => {
      if (!response.ok) throw new Error("No details");
      return describedArtistOf(await response.json());
    }).catch(() => {
      // A failed question may be asked again later.
      known.delete(id);
      return null;
    });
    known.set(id, answer);
  }
  return answer;
}

/** The same, for a menu: null until it is known. */
export function useDescribedArtist(id: string | null) {
  const [artist, setArtist] = useState<{ id: string; artist: string | null } | null>(null);
  useEffect(() => {
    if (!id || !savedSongId(id)) return;
    let live = true;
    void describedArtist(id).then((found) => { if (live) setArtist({ id, artist: found }); });
    return () => { live = false; };
  }, [id]);
  return artist?.id === id ? artist.artist : null;
}
