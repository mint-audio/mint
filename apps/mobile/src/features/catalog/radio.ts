// Radio is an action, not a page: it fills the queue and starts playing.
import { useCallback } from "react";
import type { ScreenProps, Track } from "../../types";
import { artistRadio, encode, type Mix } from "../discover/data";
import { importSong, useImportStore } from "./imports";
import type { ImportSong } from "../../services/catalog";

const artistId = /^(?:MPLA)?UC[A-Za-z0-9_-]{1,124}$/;

export function useRadio(screen: Pick<ScreenProps, "client" | "player" | "notify">) {
  const store = useImportStore();
  const { client, player, notify } = screen;
  return useCallback(async (seed: { track?: Track; artist?: string }) => {
    notify("Starting radio…");
    try {
      if (seed.artist && artistId.test(seed.artist) && store) {
        const { songs } = await artistRadio(client, seed.artist);
        if (!songs.length) throw new Error();
        const imports: ImportSong[] = songs.map(importSong);
        store.playSet(imports, item => songs[imports.indexOf(item)]?.context ?? { artistId: seed.artist! });
        return;
      }
      const seedId = seed.track?.id;
      const mix = await client.request<Mix>(`/api/music/discover?mode=${seedId ? "radio" : "for-you"}&limit=50${seedId ? `&seed=${encode(seedId)}` : ""}`);
      const tracks = mix.items.map(row => row.item).filter(track => track.id !== seedId);
      if (!tracks.length && !seed.track) throw new Error();
      player.play(seed.track ? [seed.track, ...tracks] : tracks);
    } catch { notify("Couldn’t start radio."); }
  }, [client, player, notify, store]);
}
