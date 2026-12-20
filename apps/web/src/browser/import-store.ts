import type { PlayerItem } from "../lib/player-protocol";
import {
  AcquisitionError, cobaltPlayerItems, fetchCobaltStatus, prioritizeSong, requestCobaltAlbum, requestSong, type SongContext, type LibraryState,
} from "./catalog-api";

/** One catalog song as listed by search, an artist page or an album page. */
export type ImportSong = { videoId: string | null; title: string; importable: boolean; library?: LibraryState | null;
  /** Shown in the player while the song is on its way. */
  artist?: string | null; thumbnail_url?: string | null };
export type ImportEntry = { trackId: string | null; stage: string; progress: number; error: string | null; playable: PlayerItem | null };
export type SongStatus = "unavailable" | "idle" | "importing" | "preparing" | "ready" | "failed";
/** The song that was pressed and starts as soon as Mint has it. What plays now plays on until then. */
export type Waiting = { videoId: string; title: string; artist?: string; thumb?: string };
export type ImportSnapshot = {
  entries: Readonly<Record<string, ImportEntry>>; pendingPlay: string | null; waiting: Waiting | null; active: number;
  /** Songs of the last play request are still joining the queue. */
  pending: boolean;
  /** Songs admitted for this member this session; other entries are listing state shown for display. */
  linked: ReadonlySet<string>;
};
export type ImportStoreDeps = {
  /** Replaces playback with these items (the user asked to play them). */
  play: (items: PlayerItem[]) => void;
  /** Appends items to the queue started by `play`, in order. */
  append: (items: PlayerItem[]) => void;
  onFailure?: (title: string, message: string) => void;
  /** Something in Mint itself went wrong; for administrators. */
  report?: (message: string) => void;
  /** Whether pressing a song means only that song, not the ones after it. */
  single?: () => boolean;
  fetcher?: typeof fetch;
  sleep?: (ms: number, signal: AbortSignal) => Promise<void>;
  pollMs?: number;
  maxPollMs?: number;
  concurrency?: number;
};

const videoIdPattern = /^[A-Za-z0-9_-]{11}$/;
const playableStages = new Set(["ready", "analyzing"]);
const unreachableMessage = "Couldn’t reach Mint. Try again.";
/** Mint can't get this song; shown dimmed and can't be pressed. Mint itself may still find it later. */
const unavailableStage = "unavailable";
const unavailableMessage = (title: string) => `“${title}” isn’t available.`;
/** Answers about the song itself. Any other refusal is a fault in Mint and says nothing about the song. */
const refusals = new Set([404, 409, 422]);
/** Tries to add a song, and checks on it, before Mint counts as out of reach. */
const ADD_TRIES = 4, CHECK_TRIES = 60;

export function songStatus(song: Pick<ImportSong, "importable">, entry?: ImportEntry | null): SongStatus {
  if (entry?.playable) return "ready";
  if (entry?.stage === unavailableStage) return "unavailable";
  if (entry) {
    if (entry.error || entry.stage === "failed") return "failed";
    return playableStages.has(entry.stage) ? "preparing" : "importing";
  }
  return song.importable ? "idle" : "unavailable";
}

function defaultSleep(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve) => {
    const done = () => { clearTimeout(timer); signal.removeEventListener("abort", done); resolve(); };
    const timer = setTimeout(done, ms);
    signal.addEventListener("abort", done, { once: true });
  });
}

/** One context for every song, or a function when songs come from different artists (radio). */
export type ContextSource = SongContext | ((song: ImportSong) => SongContext);
const contextFor = (source: ContextSource, song: ImportSong): SongContext => typeof source === "function" ? source(song) : source;

type Intent = {
  /** Starts with the first song that can be had, instead of only with the one that was pressed. */
  any?: boolean;
  order: string[]; cursor: number; started: boolean; played: Set<string>;
  /** Where in `order` playback is now. */
  position: number;
  /** Songs to fetch as playback approaches them. */
  ahead?: { songs: Map<string, ImportSong>; source: ContextSource };
};
const intentFor = (order: string[], extra?: Partial<Intent>): Intent => ({ order, cursor: 0, started: false, played: new Set(), position: 0, ...extra });

/** How many songs past the current one are kept ready. */
const AHEAD = 3;

/**
 * Account-wide catalog import state keyed by video ID, shared by search, artist and album pages.
 * Polls in-flight imports with bounded concurrency and backoff, and starts playback for an explicit play
 * request as soon as its song is ready unless the listener has played something else meanwhile.
 */
export class ImportStore {
  private entries: Record<string, ImportEntry> = {};
  private known = new Map<string, ImportSong>();
  /** Songs Mint turned out not to have; an older listing that still says otherwise is ignored. */
  private gone = new Set<string>();
  /** Fetched without being asked for, so nobody is told when it doesn't work. */
  private quiet = new Set<string>();
  private byTrack = new Map<string, string>();
  private requesting = new Set<string>();
  /** Songs of a play-set waiting their turn to be admitted; playback waits on them instead of skipping ahead. */
  private scheduled = new Set<string>();
  /**
   * Songs this member has admitted in this session. Listing `library` state may describe another member's
   * import, so it is display-only: only admitted songs are polled, hydrated and played.
   */
  private admitted = new Set<string>();
  /** Songs fetched ahead that have since been moved to the front of the queue. */
  private hurried = new Set<string>();
  private statusErrors = new Map<string, number>();
  private listeners = new Set<() => void>();
  private snapshot: ImportSnapshot = { entries: this.entries, pendingPlay: null, waiting: null, pending: false, active: 0, linked: new Set() };
  private intent: Intent | null = null;
  /** Library track IDs this store has queued, so a later `extend` isn't mistaken for the listener choosing something else. */
  private everPlayed = new Set<string>();
  private controller = new AbortController();
  private pumping: Promise<void> | null = null;
  private wake: (() => void) | null = null;
  private readonly fetcher: typeof fetch;
  private readonly sleep: (ms: number, signal: AbortSignal) => Promise<void>;

  constructor(private readonly deps: ImportStoreDeps) {
    this.fetcher = deps.fetcher ?? ((...args) => fetch(...args));
    this.sleep = deps.sleep ?? defaultSleep;
  }

  /** Rebinds the playback and notification callbacks (they change with the React tree). */
  connect(callbacks: Pick<ImportStoreDeps, "play" | "append" | "onFailure" | "report" | "single">) {
    Object.assign(this.deps, callbacks);
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  getSnapshot = () => this.snapshot;

  status(song: ImportSong) {
    return songStatus(song, song.videoId ? this.entries[song.videoId] : null);
  }

  /** Re-enables work after `dispose` (React may remount the owning provider). */
  resume() {
    if (!this.controller.signal.aborted) return;
    this.controller = new AbortController();
    this.kick();
  }

  dispose() {
    this.controller.abort();
    this.intent = null;
    this.wake?.();
    this.emit();
  }

  /** Records library state reported by catalog listings without overriding newer local progress. */
  seed(songs: ImportSong[]) {
    let changed = false;
    for (const song of songs) {
      if (!song.videoId || !song.library) continue;
      this.known.set(song.videoId, song);
      const current = this.entries[song.videoId], { trackId, progress } = song.library;
      const ready = playableStages.has(song.library.stage), stage = song.library.stage === "failed" ? unavailableStage : song.library.stage;
      if (this.gone.has(song.videoId) && !ready) continue;
      this.gone.delete(song.videoId);
      if (this.requesting.has(song.videoId) || this.admitted.has(song.videoId)) continue;
      if (current?.trackId === trackId && (current.playable || (current.stage === stage && current.progress === progress) ||
          (!current.error && playableStages.has(current.stage)))) continue;
      this.set(song.videoId, { trackId, stage, progress, error: null, playable: current?.trackId === trackId ? current.playable : null }, false);
      changed = true;
    }
    if (changed) { this.emit(); this.kick(); }
  }

  /** Adds one song to the library. Repeated calls while it is in flight or present are ignored. */
  /** Explicit play or queue: a song still waiting in the download queue jumps to the front. */
  private expedite(song: ImportSong, context: SongContext) {
    const videoId = song.videoId;
    if (!videoId) return;
    void this.add(song, context).then(async () => {
      const entry = this.entries[videoId];
      if (this.controller.signal.aborted || !entry?.trackId || entry.playable || !this.admitted.has(videoId)) return;
      await prioritizeSong(entry.trackId, this.controller.signal, this.fetcher);
    });
  }

  async add(song: ImportSong, context: SongContext, background = false) {
    const videoId = song.videoId;
    if (!videoId || !videoIdPattern.test(videoId) || this.requesting.has(videoId) || this.controller.signal.aborted) return;
    const status = this.status(song);
    if (status === "unavailable" || (this.admitted.has(videoId) && status !== "idle" && status !== "failed")) return;
    this.known.set(videoId, song);
    if (background) this.quiet.add(videoId); else this.quiet.delete(videoId);
    const previous = this.entries[videoId];
    this.requesting.add(videoId);
    // Keep showing listed library state while admission links it to this member.
    if (status === "idle" || status === "failed") {
      this.set(videoId, { trackId: previous?.trackId ?? null, stage: "requesting", progress: 0, error: null, playable: null });
    } else this.emit();
    const signal = this.controller.signal;
    try {
      const outcome = await this.admit(context, videoId, signal, background);
      if (signal.aborted) return;
      this.admitted.add(videoId);
      const current = this.entries[videoId];
      this.set(videoId, { trackId: outcome.trackId, stage: outcome.stage, progress: current?.trackId === outcome.trackId ? current.progress : 0,
        error: null, playable: current?.trackId === outcome.trackId ? current.playable : null });
      if (outcome.stage === "failed") this.lose(videoId);
    } catch (error) {
      if (signal.aborted) return;
      const status = error instanceof AcquisitionError ? error.status : 0;
      // A member on clean songs only is told why; every other reason is for administrators.
      if (refusals.has(status)) this.lose(videoId, status === 422 && error instanceof Error ? error.message : undefined);
      else {
        if (status >= 400 && ![429, 502, 503, 504].includes(status)) this.deps.report?.(`A song could not be asked for: the server answered ${status}`);
        this.fail(videoId, unreachableMessage);
      }
    } finally {
      this.requesting.delete(videoId);
      this.kick();
      this.advance();
    }
  }

  /** Asks for a song, again after a moment when Mint can't be reached or is busy. */
  private async admit(context: SongContext, videoId: string, signal: AbortSignal, background: boolean) {
    for (let tries = 1; ; tries++) {
      try { return await requestSong(context, videoId, signal, this.fetcher, background); }
      catch (error) {
        const answered = error instanceof AcquisitionError && ![429, 502, 503, 504].includes(error.status);
        if (answered || signal.aborted || tries >= ADD_TRIES) throw error;
        await this.sleep(500 * 2 ** tries, signal);
      }
    }
  }

  /**
   * Adds the song when needed and resolves with its library track ID as soon as this member has it (likes
   * and playlists accept songs that are still importing). Rejects when the song can't be added.
   */
  ensureTrack(song: ImportSong, context: SongContext): Promise<string> {
    return this.ensure(song, context, (videoId, entry) => this.admitted.has(videoId) && entry?.trackId ? entry.trackId : null);
  }

  /** Adds an album where needed and resolves with the library track IDs of every song of it that Mint can have, in album order. */
  async albumTracks(albumId: string, songs: ImportSong[]): Promise<string[]> {
    const wanted = songs.filter((song) => song.videoId && this.status(song) !== "unavailable");
    await this.addAlbum(albumId, wanted);
    const added = await Promise.allSettled(wanted.map((song) => this.ensureTrack(song, { albumId })));
    const ids = added.flatMap((result) => result.status === "fulfilled" ? [result.value] : []);
    if (!ids.length) throw new Error("These songs couldn’t be added. Try again.");
    return ids;
  }

  /** Like `ensureTrack`, but waits until the song can be played (queue actions need a playable item). */
  ensurePlayable(song: ImportSong, context: SongContext): Promise<PlayerItem> {
    return this.ensure(song, context, (videoId, entry) => this.admitted.has(videoId) && entry?.playable ? entry.playable : null, true);
  }

  private ensure<T>(song: ImportSong, context: SongContext, pick: (videoId: string, entry: ImportEntry | undefined) => T | null, urgent = false): Promise<T> {
    const videoId = song.videoId;
    if (!videoId || !videoIdPattern.test(videoId) || this.controller.signal.aborted || this.status(song) === "unavailable") {
      return Promise.reject(new Error(`“${song.title}” isn’t available.`));
    }
    if (urgent) this.expedite(song, context); else void this.add(song, context);
    return new Promise<T>((resolve, reject) => {
      const check = () => {
        const entry = this.entries[videoId];
        const value = pick(videoId, entry);
        if (value !== null) { stop(); resolve(value); return; }
        const requesting = this.requesting.has(videoId);
        const failed = (!!entry && (entry.stage === "failed" || entry.stage === unavailableStage || !!entry.error)) ||
          (!requesting && (!this.admitted.has(videoId) || !entry));
        if (failed || this.controller.signal.aborted) { stop(); reject(new Error(entry?.error ?? `Couldn’t add “${song.title}”.`)); }
      };
      const stop = () => { this.listeners.delete(check); };
      this.listeners.add(check);
      check();
    });
  }

  /** Adds every verified song of an album; songs already present are left alone. */
  async addAlbum(albumId: string, songs: ImportSong[]) {
    const pending = songs.filter((song) => song.videoId && !this.requesting.has(song.videoId) && this.status(song) !== "unavailable" &&
      (!this.admitted.has(song.videoId) || ["idle", "failed"].includes(this.status(song))));
    if (!pending.length || this.controller.signal.aborted) return;
    for (const song of pending) {
      this.known.set(song.videoId!, song);
      this.requesting.add(song.videoId!);
      if (["idle", "failed"].includes(this.status(song))) {
        this.set(song.videoId!, { trackId: this.entries[song.videoId!]?.trackId ?? null, stage: "requesting", progress: 0, error: null, playable: null }, false);
      }
    }
    this.emit();
    const signal = this.controller.signal;
    try {
      const outcome = await requestCobaltAlbum(albumId, signal, this.fetcher);
      if (signal.aborted) return;
      const results = new Map(outcome.tracks.map((track) => [track.videoId, track]));
      for (const song of pending) {
        const result = results.get(song.videoId!);
        const current = this.entries[song.videoId!];
        if (result?.trackId && !result.error && result.stage !== "failed") {
          this.admitted.add(song.videoId!);
          const same = current?.trackId === result.trackId;
          this.set(song.videoId!, { trackId: result.trackId, stage: result.stage ?? "queued", progress: same ? current.progress : 0,
            error: null, playable: same ? current.playable : null }, false);
        } else if (result?.trackId) {
          this.lose(song.videoId!, undefined, false);
        } else {
          // Refused without a track (not importable): dim it rather than offering a retry.
          this.set(song.videoId!, { trackId: null, stage: unavailableStage, progress: 0, error: null, playable: null }, false);
        }
      }
    } catch (error) {
      if (signal.aborted) return;
      for (const song of pending) {
        const previous = this.entries[song.videoId!];
        if (previous?.stage !== "requesting") continue;
        this.entries = { ...this.entries, [song.videoId!]: { trackId: previous.trackId, stage: "failed", progress: 0,
          error: unreachableMessage, playable: null } };
      }
      if (error instanceof AcquisitionError && error.status < 500 && error.status !== 429) this.deps.report?.(`An album could not be asked for: the server answered ${error.status}`);
      this.deps.onFailure?.("This album", unreachableMessage);
    } finally {
      for (const song of pending) this.requesting.delete(song.videoId!);
      this.emit();
      this.kick();
      this.advance();
    }
  }

  /**
   * Plays `songs` from `index`: ready songs start immediately; a song not yet in the library is added and
   * starts as soon as it becomes playable. Later songs join the queue in order once ready; with `ahead`, those
   * not in the library are added too, a few at a time as playback gets near them.
   */
  play(songs: ImportSong[], index: number, source: ContextSource, ahead = false) {
    const context = (song: ImportSong) => contextFor(source, song);
    const first = songs[index];
    if (!first?.videoId || this.controller.signal.aborted) return;
    const status = this.status(first);
    if (status === "unavailable") return;
    const rest = this.deps.single?.() ? [first] : songs.slice(index);
    this.intent = intentFor(rest.flatMap((song) => song.videoId ? [song.videoId] : []),
      ahead ? { ahead: { songs: new Map(rest.flatMap((song) => song.videoId ? [[song.videoId, song]] : [])), source } } : undefined);
    // Always admit before playing: the first song in any case, later ones when listed as in the library.
    this.expedite(first, context(first));
    for (const song of rest) if (song.videoId) this.known.set(song.videoId, song);
    for (const song of rest.slice(1)) {
      if (song.videoId && this.entries[song.videoId] && !this.admitted.has(song.videoId)) void this.add(song, context(song));
    }
    this.emit();
    this.advance();
  }

  /**
   * Adds songs to the end of the current play request, keeping it going once it has started (radio). Songs
   * join the queue in order as they become playable.
   */
  extend(songs: ImportSong[], source: ContextSource) {
    if (this.controller.signal.aborted) return;
    const listed = songs.filter((song) => song.videoId && this.status(song) !== "unavailable");
    if (!listed.length) return;
    if (!this.intent) this.intent = intentFor([], { started: true, played: new Set(this.everPlayed) });
    this.intent.order.push(...listed.map((song) => song.videoId!));
    for (const song of listed) void this.add(song, contextFor(source, song));
    this.emit();
    this.advance();
  }

  /**
   * Plays a whole listing (chart, genre, any set without an album page) like an album: the first song starts
   * as soon as it is ready while every other song is admitted a few at a time, so ordered play and shuffle
   * can run through the entire set.
   */
  playSet(songs: ImportSong[], source: ContextSource) {
    if (this.controller.signal.aborted) return;
    const listed = songs.filter((song) => song.videoId && this.status(song) !== "unavailable");
    const [first, ...rest] = listed;
    if (!first) return;
    this.intent = intentFor(listed.map((song) => song.videoId!), { any: true });
    for (const song of listed) this.known.set(song.videoId!, song);
    const pending = rest.filter((song) => !this.admitted.has(song.videoId!) || ["idle", "failed"].includes(this.status(song)));
    for (const song of pending) this.scheduled.add(song.videoId!);
    this.expedite(first, contextFor(source, first));
    void this.admitScheduled(pending, source);
    this.emit();
    this.advance();
  }

  private async admitScheduled(queue: ImportSong[], source: ContextSource) {
    const lanes = Math.min(3, queue.length);
    let next = 0;
    await Promise.all(Array.from({ length: lanes }, async () => {
      while (next < queue.length) {
        const song = queue[next++]!;
        // The first few are needed soon; the rest let songs other people are waiting for go first.
        try { await this.add(song, contextFor(source, song), next > AHEAD); } finally {
          this.scheduled.delete(song.videoId!);
          this.advance();
        }
      }
    }));
  }

  /** Plays an album from its first available song, adding the songs that are not in the library yet. */
  playAlbum(albumId: string, songs: ImportSong[]) {
    const index = songs.findIndex((song) => { const status = this.status(song); return status !== "unavailable" && status !== "failed"; });
    const start = index >= 0 ? index : songs.findIndex((song) => this.status(song) === "failed");
    if (start < 0 || this.controller.signal.aborted) return;
    this.intent = intentFor(songs.slice(start).flatMap((song) => song.videoId ? [song.videoId] : []), { any: true });
    for (const song of songs) if (song.videoId) this.known.set(song.videoId, song);
    this.emit();
    void this.addAlbum(albumId, songs);
    this.advance();
  }

  /**
   * The listener played something else: keep importing, but never take over playback. `natural` marks the
   * previous song ending on its own, which doesn't cancel a pending play request. In a Jam songs also change because
   * of other people (`shared`), which never cancels one.
   */
  playerTrackChanged(trackId: string | null, natural = false, shared = false) {
    if (!this.intent || !trackId) return;
    if (this.intent.played.has(trackId)) {
      const position = this.intent.order.findIndex((videoId) => this.entries[videoId]?.playable?.id === trackId);
      if (position > this.intent.position) { this.intent.position = position; this.advance(); }
      return;
    }
    if (shared || (natural && !this.intent.started)) return;
    this.stop();
  }

  /** Songs still on their way only join the library; they no longer play or join the queue. */
  stop() {
    if (!this.intent) return;
    this.intent = null;
    this.emit();
  }

  /** Realtime track updates for imports this store follows. */
  trackUpdate(trackId: string, stage: string, progress: number) {
    const videoId = this.byTrack.get(trackId);
    const current = videoId ? this.entries[videoId] : undefined;
    if (!videoId || !current || current.playable || (current.stage === stage && current.progress === progress)) return;
    if (!this.admitted.has(videoId)) return;
    if (stage === "failed") { this.lose(videoId); this.advance(); return; }
    this.set(videoId, { ...current, stage, progress: Math.min(1, Math.max(0, progress)), error: null });
    this.kick();
  }

  /** Resolves when no polling is in progress (used by tests and teardown). */
  async settled() {
    while (this.pumping) await this.pumping;
  }

  private set(videoId: string, entry: ImportEntry, emit = true) {
    const previous = this.entries[videoId];
    if (previous?.trackId && previous.trackId !== entry.trackId) this.byTrack.delete(previous.trackId);
    if (entry.trackId) this.byTrack.set(entry.trackId, videoId);
    this.entries = { ...this.entries, [videoId]: entry };
    if (emit) this.emit();
  }

  /** Mint couldn't be reached for this song; it can be pressed again. */
  private fail(videoId: string, message: string) {
    const previous = this.entries[videoId];
    const asked = this.asked(videoId);
    this.set(videoId, { trackId: previous?.trackId ?? null, stage: "failed", progress: 0, error: message, playable: null });
    if (asked) this.deps.onFailure?.(this.known.get(videoId)?.title ?? "This song", message);
  }

  /** Mint can't get this song. The listener only hears about the one they pressed. */
  private lose(videoId: string, message?: string, notify = this.asked(videoId)) {
    const title = this.known.get(videoId)?.title ?? "This song";
    this.gone.add(videoId);
    this.admitted.delete(videoId);
    this.set(videoId, { trackId: this.entries[videoId]?.trackId ?? null, stage: unavailableStage, progress: 0, error: null, playable: null });
    if (notify) this.deps.onFailure?.(title, message ?? unavailableMessage(title));
  }

  /** Whether the listener is waiting for this very song, not for one of the songs after it. */
  private asked(videoId: string) {
    const { intent } = this;
    if (intent?.order.includes(videoId)) return !intent.started && !intent.any && intent.order[intent.cursor] === videoId;
    return !this.quiet.has(videoId);
  }

  private emit() {
    const pendingPlay = this.intent && !this.intent.started ? this.intent.order[this.intent.cursor] ?? null : null;
    const active = Object.entries(this.entries).filter(([videoId, entry]) => (this.admitted.has(videoId) || this.requesting.has(videoId)) &&
      !entry.playable && !entry.error && entry.stage !== "failed" && entry.stage !== unavailableStage && !playableStages.has(entry.stage)).length;
    const linked = this.snapshot.linked.size === this.admitted.size ? this.snapshot.linked : new Set(this.admitted);
    const song = pendingPlay ? this.known.get(pendingPlay) : undefined, shown = this.snapshot.waiting;
    const waiting = !song ? null : shown?.videoId === pendingPlay && shown?.title === song.title ? shown
      : { videoId: pendingPlay!, title: song.title, artist: song.artist ?? undefined, thumb: song.thumbnail_url ?? undefined };
    this.snapshot = { entries: this.entries, pendingPlay, waiting, pending: this.intent !== null, active, linked };
    for (const listener of this.listeners) listener();
  }

  /** Adds the next few songs not in the library yet. */
  private fetchAhead({ ahead, order, position }: Intent) {
    if (!ahead) return;
    for (const videoId of order.slice(position + 1, position + 1 + AHEAD)) {
      const song = ahead.songs.get(videoId);
      if (song && !this.admitted.has(videoId) && this.status(song) === "idle") void this.add(song, contextFor(ahead.source, song), true);
    }
  }

  private advance() {
    const intent = this.intent;
    if (!intent) return;
    this.fetchAhead(intent);
    const collected: PlayerItem[] = [];
    while (intent.cursor < intent.order.length) {
      const entry = this.entries[intent.order[intent.cursor]!];
      if (entry?.playable) {
        collected.push(entry.playable);
        intent.played.add(entry.playable.id);
        this.everPlayed.add(entry.playable.id);
        intent.cursor++;
        continue;
      }
      const videoId = intent.order[intent.cursor]!;
      const waiting = entry && this.admitted.has(videoId) && !entry.error && entry.stage !== "failed" && entry.stage !== unavailableStage;
      if (waiting || this.requesting.has(videoId) || this.scheduled.has(videoId)) {
        // Up next and still downloading: no longer something to get around to.
        if (waiting && entry.trackId && intent.started && intent.cursor === intent.position + 1 && !this.hurried.has(videoId)) {
          this.hurried.add(videoId);
          void prioritizeSong(entry.trackId, this.controller.signal, this.fetcher);
        }
        break;
      }
      const song = intent.ahead?.songs.get(videoId);
      if (song && intent.cursor > intent.position + AHEAD && this.status(song) === "idle") break;
      if (!intent.started && !intent.any && !collected.length) { this.intent = null; this.emit(); return; }
      intent.cursor++;
    }
    if (intent.cursor >= intent.order.length) {
      this.intent = null;
      if (!intent.started && !collected.length) this.deps.onFailure?.("These songs", "These songs aren’t available.");
    }
    if (collected.length) {
      if (intent.started) this.deps.append(collected);
      else { intent.started = true; this.deps.play(collected); }
    }
    this.emit();
  }

  private kick() {
    if (this.controller.signal.aborted) return;
    this.wake?.();
    if (!this.pumping) this.pumping = this.pump().finally(() => { this.pumping = null; });
  }

  private async pump() {
    const signal = this.controller.signal;
    const max = this.deps.maxPollMs ?? 15_000, concurrency = this.deps.concurrency ?? 4;
    // A song takes about a second, so somebody waiting to hear it is kept up to date more closely.
    const waited = () => !!this.intent && !this.intent.started;
    const pace = () => this.deps.pollMs ?? (waited() ? 400 : 2000);
    let delay = pace();
    while (!signal.aborted) {
      const following = Object.entries(this.entries).filter(([videoId, entry]) => this.admitted.has(videoId) && entry.trackId &&
        !entry.playable && !entry.error && entry.stage !== "failed" && !this.requesting.has(videoId));
      if (!following.length) return;
      const before = this.entries;
      const preparing = following.filter(([, entry]) => playableStages.has(entry.stage));
      const importing = following.filter(([, entry]) => !playableStages.has(entry.stage));
      if (preparing.length) await this.hydrate(preparing.map(([, entry]) => entry.trackId!), signal);
      for (let offset = 0; offset < importing.length && !signal.aborted; offset += concurrency) {
        await Promise.all(importing.slice(offset, offset + concurrency).map(([videoId, entry]) => this.check(videoId, entry.trackId!, signal)));
      }
      if (signal.aborted) return;
      this.advance();
      delay = this.entries !== before ? pace() : Math.min(waited() ? 2000 : max, Math.round(delay * 1.5));
      await new Promise<void>((resolve) => {
        this.wake = resolve;
        void this.sleep(delay, signal).then(resolve);
      });
      this.wake = null;
    }
  }

  private async check(videoId: string, trackId: string, signal: AbortSignal) {
    try {
      const status = await fetchCobaltStatus(trackId, signal, this.fetcher);
      if (signal.aborted || this.entries[videoId]?.trackId !== trackId) return;
      this.statusErrors.delete(trackId);
      if (status.stage === "failed") { this.lose(videoId); return; }
      const current = this.entries[videoId]!;
      if (current.stage !== status.stage || current.progress !== status.progress) {
        this.set(videoId, { ...current, stage: status.stage, progress: status.progress, error: null });
      }
      if (playableStages.has(status.stage)) await this.hydrate([trackId], signal);
    } catch (error) {
      if (signal.aborted) return;
      // The song itself may be there even when asking about it doesn't work.
      await this.hydrate([trackId], signal);
      if (signal.aborted || this.entries[videoId]?.playable) return;
      const errors = (this.statusErrors.get(trackId) ?? 0) + 1;
      this.statusErrors.set(trackId, errors);
      if (errors < CHECK_TRIES) return;
      this.statusErrors.delete(trackId);
      if (error instanceof AcquisitionError) this.deps.report?.(`A song could not be followed: the server answered ${error.status}`);
      this.fail(videoId, unreachableMessage);
    }
  }

  private async hydrate(trackIds: string[], signal: AbortSignal) {
    try {
      const items = await cobaltPlayerItems(trackIds, signal, this.fetcher);
      if (signal.aborted) return;
      for (const [trackId, item] of items) {
        const videoId = this.byTrack.get(trackId);
        const current = videoId ? this.entries[videoId] : undefined;
        if (videoId && current?.trackId === trackId && !current.playable) {
          this.set(videoId, { ...current, stage: playableStages.has(current.stage) ? current.stage : "ready", progress: 1, playable: item }, false);
        }
      }
      this.emit();
    } catch {
      // Retried on the next poll.
    }
  }
}
