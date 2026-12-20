import { useEffect, useState } from "react";
import { describedArtistOf, savedSongId, songInfoPath } from "@mint/client/plugin-links";
import type { Client } from "../../types";

const known = new Map<string, Promise<string | null>>();

/** The artist of the song that describes a saved song of a plugin, asked once per song; null for any other song. */
export function describedArtist(client: Pick<Client, "request">, id: string): Promise<string | null> {
  if (!savedSongId(id)) return Promise.resolve(null);
  let answer = known.get(id);
  if (!answer) {
    answer = client.request<unknown>(songInfoPath(id)).then(describedArtistOf).catch(() => {
      // A failed question may be asked again later.
      known.delete(id);
      return null;
    });
    known.set(id, answer);
  }
  return answer;
}

/** The same, for a sheet: null until it is known. */
export function useDescribedArtist(client: Pick<Client, "request">, id: string | null) {
  const [artist, setArtist] = useState<{ id: string; artist: string | null } | null>(null);
  useEffect(() => {
    if (!id || !savedSongId(id)) return;
    let live = true;
    void describedArtist(client, id).then(found => { if (live) setArtist({ id, artist: found }); });
    return () => { live = false; };
  }, [client, id]);
  return artist?.id === id ? artist.artist : null;
}
