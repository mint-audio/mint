import { useEffect, useRef, useSyncExternalStore } from "react";
import { useLivePlayer } from "@/components/app/player";
import { getSmartShuffle, markRecommended, subscribeSmartShuffle } from "@/lib/shuffle-mode";
import { likesStore } from "@/components/app/likes-store";
import { loadLibraryArtistLink } from "./catalog-api";
import { useImports, useImportStore } from "./imports";
import { RadioStation } from "./radio";
import { radioDeps } from "./radio-host";
import type { SongRowSong } from "./song-row";

/** A new song is mixed in after this many songs (one more half the time), so roughly one in four is a recommendation. */
const GAP = 3;

type Pending = { videoId: string };

/** First credited artist of a track ("A, B & C" -> "A"). */
const leadArtist = (name: string) => name.split(/,|&|\bfeat\.?\b|\bx\b/i)[0]?.trim() ?? name;

/**
 * Smart shuffle: while shuffle and smart shuffle are both on, finds songs that fit what is being shuffled (artists in
 * the queue and the artists around them), adds them to the library and slips one in every few songs. Not the radio
 * and not the host: it never replaces the queue, it only adds to it.
 */
export function SmartShuffleHost() {
  const store = useImportStore();
  const player = useLivePlayer();
  const imports = useImports();
  const state = player?.state;
  // The choice is remembered while shuffle is off (or the player is still loading); it only acts on top of shuffle.
  const smart = useSyncExternalStore(subscribeSmartShuffle, getSmartShuffle, () => false) && !!state?.shuffle;
  const command = player?.command;
  const stations = useRef(new Map<string, RadioStation>());
  const artistIds = useRef(new Map<string, string | null>());
  const pending = useRef<Pending | null>(null);
  const finding = useRef(false);
  const failures = useRef(0);
  const since = useRef(1);
  const gap = useRef(GAP);
  const lastTrack = useRef<string | null>(null);

  useEffect(() => {
    if (!smart) { pending.current = null; return; }
    if (!store || !state?.track || !command) return;
    if (lastTrack.current !== state.track.id) {
      if (lastTrack.current) since.current++;
      lastTrack.current = state.track.id;
    }

    const wait = pending.current;
    if (wait) {
      const entry = imports.entries[wait.videoId];
      if (entry?.error || entry?.stage === "failed" || entry?.stage === "unavailable") {
        pending.current = null; failures.current++;
      } else if (entry?.playable) {
        const index = state.queue.findIndex((item) => item.queueId === state.track?.queueId);
        const ahead = index >= 0 ? state.queue.length - index - 1 : 0;
        if (since.current >= gap.current || ahead < 2) {
          const item = entry.playable;
          pending.current = null; since.current = 0; failures.current = 0;
          gap.current = GAP + (Math.random() < 0.5 ? 1 : 0);
          markRecommended(item.id);
          void command({ action: "next-in-queue", item });
        }
      }
      return;
    }
    if (finding.current || failures.current >= 5) return;

    // Find the next pick from an artist in what is being shuffled.
    finding.current = true;
    const names = [state.track, ...state.queue].flatMap((item) => item.artist && !likesStore().isBlocked({ artist: item.artist }) ? [leadArtist(item.artist)] : []);
    const name = names[Math.floor(Math.random() * names.length)];
    void (async () => {
      try {
        if (!name) return;
        const key = name.toLowerCase();
        let id = artistIds.current.get(key);
        if (id === undefined) {
          id = await loadLibraryArtistLink(name).catch(() => null);
          artistIds.current.set(key, id);
        }
        if (!id) { failures.current++; return; }
        let station = stations.current.get(id);
        if (!station) { station = new RadioStation(id, radioDeps, null, undefined, true); stations.current.set(id, station); }
        const [song] = await station.next(1) as SongRowSong[];
        if (!song?.videoId) { failures.current++; return; }
        await store.add(song, { artistId: song.artistId ?? id });
        if (store.getSnapshot().entries[song.videoId]) pending.current = { videoId: song.videoId };
        else failures.current++;
      } catch { failures.current++; } finally {
        finding.current = false;
      }
    })();
  }, [smart, state, imports, store, command]);

  return null;
}
