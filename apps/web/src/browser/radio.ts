import { needsMore } from "@mint/client/queue";
import type { PlayerItem, PlayerState } from "@/lib/player-protocol";
import type { SongRowSong } from "./song-row";

export type { RadioSeed } from "@/lib/browser-actions";

export type RadioArtist = { songs: SongRowSong[]; related: { id: string; name: string }[] };
export type RadioDeps = {
  /** An artist's top songs and the artists related to them. */
  loadArtist: (id: string) => Promise<RadioArtist>;
  /** Every song the catalog lists for an artist (used when the top songs run out). */
  loadAllSongs: (id: string) => Promise<SongRowSong[]>;
  /** Whether the listener blocked a song or artist. Asked for every pick, so a block counts while the radio plays. */
  blocked?: (song: { id?: string | null; artist?: string | null }) => boolean;
  random?: () => number;
};

/** Anything that hands out the next songs for a continuing queue. */
export type SongFeed = { readonly seedArtistId: string; next(count: number): Promise<SongRowSong[]> };

/** How many of the first unplayed songs of an artist a pick chooses between: popular songs lead, but not always the same ones. */
const PICK_WINDOW = 8;
/** Share of picks that come back to the seed artist rather than wandering to related artists. */
const SEED_SHARE = 0.4;

/**
 * An endless station. It starts from a seed artist, alternates between that artist and the artists around it, and
 * keeps widening through related artists, never repeating a song it has already handed out. The caller asks for the
 * next few songs whenever the queue runs low, so the radio can continue for as long as the listener wants.
 */
export class RadioStation {
  private readonly played = new Set<string>();
  private readonly pools = new Map<string, SongRowSong[]>();
  private readonly expanded = new Set<string>();
  private readonly fullyLoaded = new Set<string>();
  private frontier: { id: string; name: string }[] = [];
  private readonly seen = new Set<string>();
  private last: string | null = null;
  private readonly random: () => number;

  constructor(readonly seedArtistId: string, private readonly deps: RadioDeps, readonly seedSong?: SongRowSong | null, primed?: SongRowSong[],
    /** Favor songs that aren't in the listener's library yet (smart shuffle's new picks). */ private readonly fresh = false) {
    this.random = deps.random ?? Math.random;
    if (primed?.length) this.pools.set(seedArtistId, primed.map((song) => ({ ...song, artistId: seedArtistId })));
    this.seen.add(seedArtistId);
  }

  /** The seed song first (for a song radio), then the next picks. Fewer than `count` only when the catalog runs dry. */
  async next(count: number): Promise<SongRowSong[]> {
    const picks: SongRowSong[] = [];
    const seed = this.seedSong;
    if (seed?.videoId && !this.played.has(seed.videoId)) {
      this.played.add(seed.videoId);
      picks.push({ ...seed, artistId: seed.artistId ?? this.seedArtistId });
    }
    let misses = 0;
    while (picks.length < count && misses < 12) {
      const song = await this.pick(picks);
      if (!song) { misses++; continue; }
      misses = 0;
      picks.push(song);
    }
    return picks;
  }

  private async pick(batch: SongRowSong[]): Promise<SongRowSong | null> {
    const useSeed = this.random() < SEED_SHARE || !this.played.size;
    let artistId = useSeed ? this.seedArtistId : this.takeFromFrontier() ?? this.seedArtistId;
    // Don't stack the same artist back to back when there is somewhere else to go.
    if (artistId === this.last && batch.length && this.frontier.length) artistId = this.takeFromFrontier() ?? artistId;
    // The opening pick uses whatever is already known; the full artist loads for later picks.
    const early = !this.played.size && !this.fresh ? this.pools.get(artistId) : undefined;
    const pool = early?.length ? early : await this.pool(artistId);
    // Starting a station from an artist overrides blocking them.
    const playable = (song: SongRowSong) => !!song.videoId && song.importable && !this.played.has(song.videoId)
      && !this.deps.blocked?.({ id: song.library?.trackId, artist: artistId === this.seedArtistId ? null : song.artist });
    let candidates = pool.filter(playable);
    if (!candidates.length && !this.fullyLoaded.has(artistId)) {
      this.fullyLoaded.add(artistId);
      try {
        const all = await this.deps.loadAllSongs(artistId);
        const known = new Set(pool.map((song) => song.videoId));
        const extra = all.filter((song) => !known.has(song.videoId)).map((song) => ({ ...song, artistId }));
        this.pools.set(artistId, [...pool, ...extra]);
        candidates = extra.filter(playable);
      } catch { /* the artist's other songs are optional */ }
    }
    if (!candidates.length) return null;
    // The opening song comes from the library when possible, so it plays without waiting for a download.
    if (!this.played.size && !this.fresh) {
      const ready = candidates.filter((song) => song.library && (song.library.stage === "ready" || song.library.stage === "analyzing"));
      if (ready.length) candidates = ready;
    }
    if (this.fresh) {
      const unheard = candidates.filter((song) => !song.library);
      if (unheard.length) candidates = unheard;
    }
    const window = !this.played.size && !this.fresh && candidates.some((song) => song.library) ? candidates : candidates.slice(0, PICK_WINDOW);
    const song = window[Math.floor(this.random() * window.length)]!;
    this.played.add(song.videoId!);
    this.last = artistId;
    return song;
  }

  private takeFromFrontier(): string | null {
    while (this.frontier.length) {
      const index = Math.floor(this.random() * this.frontier.length);
      const [next] = this.frontier.splice(index, 1);
      if (next) return next.id;
    }
    return null;
  }

  private async pool(artistId: string): Promise<SongRowSong[]> {
    const cached = this.pools.get(artistId);
    if (cached && this.expanded.has(artistId)) return cached;
    this.expanded.add(artistId);
    try {
      const loaded = await this.deps.loadArtist(artistId);
      this.pools.set(artistId, loaded.songs.map((song) => ({ ...song, artistId })));
      for (const related of loaded.related) {
        if (this.seen.has(related.id)) continue;
        this.seen.add(related.id);
        this.frontier.push(related);
      }
    } catch {
      if (!cached) this.pools.set(artistId, []);
    }
    return this.pools.get(artistId) ?? [];
  }
}

/**
 * The rest of one artist's catalog, for when a listener plays or shuffles the artist: songs already in their queue
 * are skipped, and the remainder is handed out in catalog order (or shuffled) as the queue needs more.
 */
export class CatalogFeed implements SongFeed {
  private remaining: SongRowSong[] | null = null;

  constructor(readonly seedArtistId: string, private readonly loadAll: (id: string) => Promise<SongRowSong[]>,
    private readonly queued: SongRowSong[], private readonly shuffle: boolean, private readonly random: () => number = Math.random) {}

  async next(count: number): Promise<SongRowSong[]> {
    if (!this.remaining) {
      const skip = new Set(this.queued.filter((song, index) => song.library || index === 0).map((song) => song.videoId));
      const all = await this.loadAll(this.seedArtistId).catch(() => [] as SongRowSong[]);
      const seen = new Set<string>();
      const merged = [...this.queued, ...all].filter((song) => {
        if (!song.videoId || !song.importable || skip.has(song.videoId) || seen.has(song.videoId)) return false;
        seen.add(song.videoId);
        return true;
      });
      if (this.shuffle) for (let i = merged.length - 1; i > 0; i--) { const j = Math.floor(this.random() * (i + 1)); [merged[i], merged[j]] = [merged[j]!, merged[i]!]; }
      this.remaining = merged.map((song) => ({ ...song, artistId: song.artistId ?? this.seedArtistId }));
    }
    return this.remaining.splice(0, count);
  }
}

/**
 * The song Autoplay should follow now, or null when it must stay out: nothing to follow, enough songs left, or
 * something else (a press still loading, a Jam, the DJ, smart shuffle, a radio) decides what comes next.
 */
export function autoplaySeed({ state, autoplay, blocked, smartShuffle, run }: {
  state: PlayerState; autoplay: boolean; blocked: boolean; smartShuffle: boolean; run: { started: boolean; loading: boolean } | null;
}): PlayerItem | null {
  if (!autoplay || blocked || smartShuffle && state.shuffle || state.loading || state.transitioning) return null;
  // A continuation that never started was abandoned for whatever is playing now.
  if (run && (run.started || run.loading)) return null;
  const index = state.queue.findIndex((item) => item.queueId === state.track?.queueId);
  if (index < 0) return null;
  // Long queues arrive in pages, so the songs at hand are not all that is left.
  const remaining = state.queueTotal - state.queueOffset - index - 1;
  return needsMore({ playing: state.playing, repeat: state.repeat, remaining }) ? state.queue.at(-1) ?? null : null;
}
