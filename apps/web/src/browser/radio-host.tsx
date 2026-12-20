import { useEffect, useRef, useSyncExternalStore } from "react";
import { discoverySchema } from "@mint/client";
import { pickNext } from "@mint/client/queue";
import { likesStore } from "@/components/app/likes-store";
import { useLivePlayer } from "@/components/app/player";
import { useHosting } from "@/components/app/host/host-provider";
import { useToast } from "@/components/ui/toast";
import { notifyBrowserActions, registerBrowserActions, catalogArtistId } from "@/lib/browser-actions";
import { useJamBadge } from "@/lib/jam-bridge";
import { playAlong } from "@/lib/play-along";
import { getAutoplay, getSmartShuffle, subscribeAutoplay } from "@/lib/shuffle-mode";
import { songFromArtistItem } from "./catalog-pages";
import { loadLibraryAlbumLink, loadLibraryArtistLink, loadAlbum, loadArtist, loadArtistSongs } from "./catalog-api";
import { followStore } from "./artist-follows";
import { useImports, useImportStore } from "./imports";
import { autoplaySeed, CatalogFeed, RadioStation, type RadioDeps, type RadioSeed, type SongFeed } from "./radio";
import type { SongRowSong } from "./song-row";

/** Songs handed to the queue per top-up, and how many may be waiting before the next top-up. */
const BATCH = 6, LOW_WATER = 4;
/** How long Autoplay waits after finding nothing. */
const AUTOPLAY_RETRY_MS = 30_000;

type Active = { station: SongFeed; quiet: boolean; title: string; handed: string[]; queued: Set<string>; chain: Promise<unknown>; trackIds: Set<string>; started: boolean; loading: boolean; empty: number; attempts: number };

/** What radio and smart shuffle choose from: everything but the songs and artists the listener blocked. */
export const radioDeps: RadioDeps = {
  loadArtist: async (id) => {
    const [artist] = await Promise.all([loadArtist(id), likesStore().load()]);
    return {
      songs: artist.items.filter((item) => item.kind === "song").map(songFromArtistItem),
      related: artist.items.filter((item) => item.kind === "artist" && item.provider_id !== id && !likesStore().isBlocked({ artist: item.title })).map((item) => ({ id: item.provider_id, name: item.title })),
    };
  },
  loadAllSongs: async (id) => (await loadArtistSongs(id)).songs.map(songFromArtistItem),
  blocked: (song) => likesStore().isBlocked(song),
};

/**
 * Runs the listener's radio: starts a station from a seed, then keeps the queue topped up with new songs (adding
 * them to the library as it goes) until the listener plays something else. Any other queue that runs out carries on
 * with similar songs from the library (Autoplay). Separate from whoever hosts the music (host-provider.tsx).
 */
export function RadioHost() {
  const store = useImportStore();
  const player = useLivePlayer();
  const imports = useImports();
  const { showToast } = useToast();
  const active = useRef<Active | null>(null);
  const toast = useRef(showToast);
  toast.current = showToast;
  const autoplay = useSyncExternalStore(subscribeAutoplay, getAutoplay, () => true);
  const jam = useJamBadge().active, hosted = !!useHosting()?.active;

  useEffect(() => {
    void followStore.load();
    return registerBrowserActions({
      following: (id) => followStore.has(id),
      toggleFollow: (artist) => followStore.toggle(artist),
      startRadio: (seed) => { void begin(seed); },
      continueArtist: (request) => {
        const queued = request.queued as SongRowSong[];
        const first = queued[0];
        if (!first?.videoId) return;
        const station = new CatalogFeed(request.artistId, radioDeps.loadAllSongs, queued, request.shuffle);
        const handed = queued.filter((song, index) => song.videoId && (song.library || index === 0)).map((song) => song.videoId!);
        active.current = { station, quiet: true, title: "This artist", handed, queued: new Set(handed), chain: Promise.resolve(),
          trackIds: new Set(), started: false, loading: false, empty: 0, attempts: 0 };
      },
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [store]);

  async function resolveArtist(seed: RadioSeed) {
    const direct = catalogArtistId(seed.artistId);
    if (direct) return direct;
    const name = seed.artistName ?? (seed.kind === "artist" ? seed.title : null);
    const linked = name ? await loadLibraryArtistLink(name).catch(() => null) : null;
    if (linked || seed.kind !== "album") return linked;
    // Albums often credit several or "various" artists: the catalog album page names the lead artist.
    const albumId = seed.albumId ?? (name ? await loadLibraryAlbumLink(name, seed.title).catch(() => null) : null);
    const album = albumId ? await loadAlbum(albumId).catch(() => null) : null;
    const lead = album?.artist_ids.map((id) => catalogArtistId(id)).find((id) => !!id);
    if (lead) return lead;
    const first = name?.split(/\s*(?:,|&|;| feat\.? | with | and )\s*/i)[0]?.trim();
    return first && first !== name ? loadLibraryArtistLink(first).catch(() => null) : null;
  }

  const contextFor = (station: SongFeed) => (song: SongRowSong) => ({ artistId: song.artistId ?? station.seedArtistId });

  async function begin(seed: RadioSeed) {
    if (!store) return;
    const label = `${seed.kind === "song" ? seed.song?.title ?? seed.title : seed.title} radio`;
    const artistId = await resolveArtist(seed);
    if (!artistId) { toast.current(`Couldn’t find a catalog artist to start ${label}.`, "error"); return; }
    const station = new RadioStation(artistId, radioDeps, seed.kind === "song" ? seed.song as SongRowSong | null : null, seed.songs as SongRowSong[] | undefined);
    const run: Active = { station, quiet: false, title: label, handed: [], queued: new Set(), chain: Promise.resolve(), trackIds: new Set(), started: false, loading: true, empty: 0, attempts: 0 };
    active.current = run;
    await launch(run);
  }

  /** Hands the first songs to the player (replacing playback); retried with fresh picks if none can be added. */
  async function launch(run: Active) {
    if (!store) return;
    run.attempts++;
    // One song first so playback begins as soon as it is ready; the top-up below queues the rest.
    const songs = await run.station.next(1);
    if (active.current !== run) return;
    if (!songs.length) { active.current = null; toast.current(`${run.title} has no songs available right now.`, "error"); return; }
    run.handed.push(...songs.map((song) => song.videoId!));
    run.loading = false;
    run.queued.add(songs[0]!.videoId!);
    store.play(songs, 0, contextFor(run.station));
  }

  useEffect(() => {
    const run = active.current;
    const state = player?.state;
    if (run?.quiet && (!autoplay || jam)) { active.current = null; return; }
    if (!run || !store || !state || run.loading) return;
    for (const videoId of run.handed) {
      const playable = imports.entries[videoId]?.playable;
      if (playable) run.trackIds.add(playable.id);
    }
    const currentId = state.track?.id ?? null;
    if (currentId && run.trackIds.has(currentId)) run.started = true;
    else if (run.started) { active.current = null; notifyBrowserActions(); return; }
    // Songs after the first are only ever appended to the queue, never played over the current song.
    const dead = (videoId: string) => {
      const entry = imports.entries[videoId];
      return !!entry && !entry.playable && (!!entry.error || entry.stage === "failed" || entry.stage === "unavailable");
    };
    if (run.started) {
      for (const videoId of run.handed) {
        if (run.queued.has(videoId)) continue;
        const item = imports.entries[videoId]?.playable;
        if (item) { run.queued.add(videoId); run.chain = run.chain.then(() => player?.command({ action: "add-to-queue", item })); }
        else if (dead(videoId)) run.queued.add(videoId);
      }
    }
    const waiting = run.handed.filter((videoId) => !run.queued.has(videoId) && !dead(videoId)).length;
    if (!run.started) {
      if (run.quiet) { if (!waiting && imports.pendingPlay === null && run.handed.every(dead)) active.current = null; return; }
      // Nothing playable came back (every pick failed): start over with new songs, a few times.
      // Only when every handed song failed; a playable song the player hasn't picked up yet must not be replaced.
      const failed = run.handed.every((videoId) => {
        const entry = imports.entries[videoId];
        return !!entry && !entry.playable && (!!entry.error || entry.stage === "failed" || entry.stage === "unavailable");
      });
      if (!waiting && failed && imports.pendingPlay === null && run.attempts < 3) { run.loading = true; void launch(run); }
      else if (!waiting && failed && imports.pendingPlay === null) { active.current = null; toast.current(`Couldn’t start ${run.title}.`, "error"); }
      return;
    }
    const index = state.queue.findIndex((item) => item.id === currentId);
    const ahead = index >= 0 ? state.queue.length - index - 1 : 0;
    if (ahead + waiting >= LOW_WATER) return;
    run.loading = true;
    void run.station.next(BATCH).then((songs) => {
      if (active.current !== run) return;
      run.loading = false;
      if (!songs.length) {
        if (++run.empty >= 2) { active.current = null; if (!run.quiet) toast.current(`${run.title} ran out of new songs.`, "neutral"); }
        return;
      }
      run.empty = 0;
      run.handed.push(...songs.map((song) => song.videoId!));
      const context = contextFor(run.station);
      for (const song of songs) void store.add(song, context(song));
    }).catch(() => { run.loading = false; });
  }, [player?.state, imports, store, autoplay, jam]);

  const follow = useRef<() => ReturnType<typeof autoplaySeed>>(() => null);
  follow.current = () => player ? autoplaySeed({ state: player.state, autoplay, smartShuffle: getSmartShuffle(), run: active.current,
    blocked: player.busy || playAlong.on || jam || hosted || imports.pending }) : null;
  const queue = useRef(player?.state.queue);
  queue.current = player?.state.queue;
  const finding = useRef(false), retryAt = useRef(0);
  const command = player?.command;
  useEffect(() => {
    const last = follow.current();
    if (!last || !command || finding.current || Date.now() < retryAt.current) return;
    finding.current = true;
    void (async () => {
      let added = false;
      try {
        const response = await fetch(`/api/music/discover?mode=radio&limit=50&seed=${encodeURIComponent(last.id)}`, { credentials: "same-origin", cache: "no-store" });
        if (!response.ok) throw new Error("Similar songs are unavailable.");
        const { items } = discoverySchema.parse(await response.json());
        // Almost every command cancels one that is still loading, so never add over a newer choice.
        if (follow.current()?.queueId !== last.queueId) { added = true; return; }
        const [item] = pickNext(items.map((row) => row.item), queue.current ?? [], 1);
        if (item) added = await command({ action: "add-to-queue", item });
      } catch { /* Nobody asked for these songs; it is tried again later. */ }
      finally {
        finding.current = false;
        if (!added) retryAt.current = Date.now() + AUTOPLAY_RETRY_MS;
      }
    })();
  }, [player?.state, player?.busy, imports.pending, jam, hosted, autoplay, command]);

  return null;
}
