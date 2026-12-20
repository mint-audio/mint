import { SING_LOOK_MS, SING_WAIT_MS, singCopies, singFile, type SingCopy } from "@mint/client/sing";
import * as z from "zod";
import { artworkPath } from "@mint/core/artwork";
import { BrowserDSP } from "./browser-dsp";
import { itemCollection, loadCollection, shuffled } from "./browser-catalog";
import { defaultDsp, dspSchema, playerItemSchema, type PlayerCommand, type PlayerItem, type PlayerState } from "./player-protocol";
import type { PlayerAnalysis } from "./player-analysis";
import type { DeviceState } from "@mint/core/devices";
import { normalizationGain, smartTransition } from "./smart-fades";
import { inOrder, mixOrder, BRIEF_QUEUE_MS, spreadShuffled } from "@mint/client/queue";
import { END_OF_SONG, SLEEP_FADE_MS, sleepLeft, sleepTime, sleepVolume } from "@mint/client/sleep";
import { getShuffleMode } from "./shuffle-mode";
import { fetchQueue, queueContextSchema, type QueueContext, type QueueEdit, type QueuePage } from "./progressive-queue";

const snapshotSchema = z.object({
  version: z.literal(1), queue: z.array(playerItemSchema.extend({ type: z.literal("track"), id: z.uuid(), queueId: z.union([z.string().regex(/^\d+$/), z.uuid()]) })).max(50_000),
  index: z.number().int().nonnegative(), time: z.number().finite().nonnegative(),
  shuffle: z.boolean(), repeat: z.number().int().min(0).max(2), volume: z.number().min(0).max(100), dsp: dspSchema,
  order: z.array(z.string()).max(50_000),
  format: z.enum(["original", "mp3"]).default("original"), speed: z.number().min(.5).max(2).default(1),
  context: queueContextSchema.optional(),
});

/** The song can't be fetched right now, such as one that isn't downloaded while offline. */
class Unavailable extends Error {}

const RETRY_MS = 2000, PAGE_RETRY_MS = 10_000;
/** A loaded song needs about this long from play() to its first sound. */
const JOIN_LEAD_MS = 30;

/** What a listener reads. Mint's own errors are already plain; the browser's are not. */
export function playbackMessage(error: unknown) {
  if (error instanceof DOMException) return "This song couldn’t play. Try again or skip to the next one.";
  if (error instanceof TypeError || error instanceof z.ZodError || !(error instanceof Error)) return "Something went wrong. Check your connection and try again.";
  return error.message;
}

const STARTS_SONG = new Set<PlayerCommand["action"]>(["play", "collection", "resume", "next", "previous", "skip", "back"]);

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

export class NativePlayer {
  private queue: PlayerItem[] = [];
  private order: string[] = [];
  private index = 0;
  private sequence = 0;
  private shuffle = false;
  private repeat = 0;
  private element: HTMLAudioElement;
  private dsp: BrowserDSP;
  private request?: AbortController;
  private transitionGeneration = 0;
  private transitioning = false;
  private transitionPending = false;
  private prepared?: string;
  private failedPreload?: string;
  private fadeTimer?: ReturnType<typeof setTimeout>;
  private joinTimer?: ReturnType<typeof setTimeout>;
  private listeners: Array<() => void> = [];
  private disposed = false;
  private starting?: symbol;
  private restoredTime = 0;
  private lastSaved = 0;
  private saveFailed = false;
  private pageRetryAt = 0;
  private mediaTrack?: string;
  private storageKey: string;
  private storage?: Storage;
  private analysis = new Map<string, PlayerAnalysis | null>();
  private analysisChecked = new Map<string, number>();
  private sources = new Map<HTMLAudioElement, string>();
  private transitionDetail = "Transitions off";
  private format: "original" | "mp3" = "original";
  private context?: QueueContext;
  /** The songs last cleared, or where the server keeps them, until something else plays. */
  private cleared?: PlayerItem[] | string;
  private contextRestored = false;
  /** The queue before this one, to go back to after a stray tap. */
  private earlier?: { queue: PlayerItem[]; order: string[]; index: number; time: number; shuffle: boolean; context?: QueueContext };
  private queueSince = 0;
  private shared = false;
  /** The song here couldn't be played, and Play or another song tries again. */
  private failed = false;
  private windowLoad?: Promise<number>;
  private duckFactor = 1;
  private baseVolume = 1;
  private singVoice?: number;
  private copies?: ReturnType<typeof singCopies>;
  private singTimer?: ReturnType<typeof setInterval>;
  private singWorking = false;
  /** The song that waits, paused, for its copy. */
  private singHold?: { track: PlayerItem; since: number };
  /** The listener didn't want to wait for this one. */
  private singSkip?: string;
  private swapping = false;
  private sleepAt: number | null = null;
  private slept = false;
  private sleepTimer?: ReturnType<typeof setTimeout>;
  private following = false;
  /** The speed the listener chose. A Jam or another device keeps its own. */
  private rate = 1;
  private speaker?: HTMLAudioElement;
  private ownVolume?: number;
  // Trouble since a song last played properly.
  private wantsPlay = false;
  private retried = false;
  private failures = 0;
  private tried = new Set<string>();
  private origin?: { queueId: string; time: number };
  private startedAt = 0;
  private retryTimer?: ReturnType<typeof setTimeout>;

  constructor(private options: {
    memberId: string; elements: [HTMLAudioElement, HTMLAudioElement];
    update: (state: PlayerState) => void; error: (message: string) => void;
    /** Trouble the listener needn't hear about, and the technical cause behind a plain message. */
    quiet?: (error: unknown) => void;
    fetcher?: typeof fetch; storage?: Storage;
    /** The lock screen or a media key asks for something. True when it was taken care of, as in a Jam. */
    media?: (command: PlayerCommand) => boolean;
    source?: (track: PlayerItem, format: "original" | "mp3") => Promise<string>;
    analysis?: (id: string) => Promise<PlayerAnalysis | null>;
    /** Asks the server for a copy of a song with the singer apart. Missing where this browser couldn't play one. */
    sing?: (id: string) => Promise<{ state: SingCopy }>;
  }) {
    this.storageKey = `mint:player:v3:${options.memberId}`;
    this.element = options.elements[0];
    this.dsp = new BrowserDSP(options.elements);
    this.copies = options.sing && singCopies(options.sing);
    try { this.storage = options.storage ?? (typeof window !== "undefined" ? window.localStorage : undefined); }
    catch (error) { this.quiet(error); }
    for (const element of options.elements) {
      element.preload = "metadata";
      this.hear(element);
    }
    this.restore();
    this.installMediaSession();
    this.emit();
  }

  private hear(element: HTMLAudioElement) {
    for (const name of ["playing", "pause", "timeupdate", "durationchange", "volumechange", "waiting", "seeked"]) {
      this.listen(element, name, () => {
        if (element !== this.element || this.disposed) return;
        if (name === "volumechange" && element === this.speaker) this.baseVolume = element.volume;
        this.emit();
        if (name === "timeupdate") {
          if (!element.paused && element.currentTime - this.startedAt > 3) this.settle();
          if (Date.now() - this.lastSaved > 5000) this.persist();
          void this.transition().catch((error: unknown) => this.quiet(error));
        }
      });
    }
    this.listen(element, "ended", () => { if (element === this.element && !this.disposed) { this.settle(); void this.start(() => this.next(true)).catch((error: unknown) => this.report(error)); } });
    this.listen(element, "error", () => {
      if (this.disposed) return;
      if (element !== this.element) {
        // A speaker that was let go.
        if (!this.options.elements.includes(element)) return;
        this.failedPreload = this.prepared; this.prepared = undefined; this.quiet(new Error("The next song could not preload.")); return;
      }
      void this.recover().catch((error: unknown) => this.report(error));
    });
  }

  /** What plays now: this tab's element, or a speaker. */
  get output() { return this.element; }

  /** The elements in use. A speaker is alone: it has no second deck to fade into. */
  private get decks() { return this.speaker ? [this.speaker] : this.options.elements; }

  /** Carries on from the same spot on a speaker, or back in this tab with null. */
  async playOn(speaker: HTMLAudioElement | null, paused = false) {
    if (!speaker && !this.speaker || this.disposed) return;
    const state = this.getState(), playing = state.playing && !paused;
    this.pause(); this.unload();
    this.restoredTime = state.time;
    if (speaker) {
      // The speaker keeps its own loudness, and this tab gets its own back later.
      if (!this.speaker) this.ownVolume = this.baseVolume;
      this.hear(speaker); this.baseVolume = speaker.volume;
    } else this.baseVolume = this.ownVolume ?? this.baseVolume;
    if (!speaker) this.ownVolume = undefined;
    this.speaker = speaker ?? undefined;
    this.element = speaker ?? this.options.elements[0];
    this.applyVolume();
    this.dsp.select(this.element);
    this.emit();
    if (state.track && playing) await this.start(() => this.resume());
  }

  private listen(target: EventTarget, name: string, handler: EventListener) {
    target.addEventListener(name, handler);
    this.listeners.push(() => target.removeEventListener(name, handler));
  }

  private report(error: unknown) {
    if (this.disposed || (error instanceof DOMException && error.name === "AbortError")) return;
    const message = playbackMessage(error);
    if (!(error instanceof Error) || message !== error.message) this.quiet(error);
    this.options.error(message);
  }

  private quiet(error: unknown) {
    if (!this.disposed && !(error instanceof DOMException && error.name === "AbortError")) this.options.quiet?.(error);
  }

  private settle() {
    clearTimeout(this.retryTimer); this.retryTimer = undefined;
    this.retried = false; this.failures = 0; this.origin = undefined; this.tried.clear();
  }

  private unload() {
    this.element.pause(); this.element.removeAttribute("src"); this.element.load(); this.releaseSource(this.element);
  }

  /** The current song broke: try it once more from the same spot, then move on. Three in a row stops. */
  private async recover() {
    const track = this.queue[this.index], time = this.getState().time || this.restoredTime, cause = this.element.error;
    if (track && this.hasSinger(this.element)) this.copies?.forget(track.id);
    if (cause) this.quiet(new Error(`Song failed with media error ${cause.code}: ${cause.message}`));
    this.starting = undefined; this.cancelTransition(); this.unload(); this.restoredTime = time;
    // Paused: Play loads it again from here.
    if (!track || !this.wantsPlay) { this.emit(); return; }
    if (!this.retried) {
      this.retried = true;
      this.retryTimer = setTimeout(() => { void this.start(() => this.onward(this.index, this.restoredTime)).catch((error: unknown) => this.report(error)); }, RETRY_MS);
      this.emit(); return;
    }
    // A Jam or the device it follows moves on when its song is over, not when this one can't play it.
    if (this.shared) { this.giveUp({ queueId: track.queueId!, time }); this.options.error(`Couldn’t play ${track.title}.`); return; }
    this.failures++; this.retried = false;
    this.origin ??= { queueId: track.queueId!, time };
    this.tried.add(track.queueId!);
    const origin = this.origin;
    if (this.failures < 3) {
      try { await this.start(() => this.next()); }
      catch (error) {
        if (!(error instanceof DOMException && error.name === "AbortError")) this.giveUp(origin);
        throw error;
      }
      if (this.disposed) return;
      if (this.wantsPlay) { this.options.error(`Couldn’t play ${track.title}. Skipped.`); return; }
    }
    const message = this.failures < 3 ? `Couldn’t play ${track.title}.` : "Playback stopped. Check your connection and press Play to try again.";
    this.giveUp(origin);
    this.options.error(message);
  }

  /** Stops on the song where the trouble began, so Play carries on from there. */
  private giveUp(origin?: { queueId: string; time: number }) {
    const index = this.queue.findIndex((item) => item.queueId === origin?.queueId);
    this.pause(); this.unload();
    if (origin && index >= 0) { this.index = index; this.restoredTime = origin.time; }
    this.failed = true;
    this.settle(); this.emit(); this.persist();
  }

  /** Plays the first song from here on that can be fetched and isn't known to be broken. */
  private async onward(index: number, time = 0, paused = false) {
    const size = this.queue.length, end = this.shared ? index + 1 : this.repeat === 2 && !this.context ? size + this.index + 1 : size;
    const origin = this.origin ?? { queueId: this.queue[index % size]?.queueId ?? "", time };
    let unavailable: Unavailable | undefined;
    for (let i = index; i < end; i++) {
      const track = this.queue[i % size]!;
      if (this.tried.has(track.queueId!)) continue;
      try { return await this.select(i % size, i === index ? time : 0, paused); }
      catch (error) {
        if (!(error instanceof Unavailable)) throw error;
        unavailable ??= error;
      }
    }
    this.giveUp(origin);
    if (unavailable) throw unavailable;
  }

  private isSameAlbumSequence(track: PlayerItem | null | undefined): boolean {
    if (!track || this.shuffle || !track.albumId || !track.album) return false;
    const prev = this.queue[this.index - 1];
    const next = this.queue[this.index + 1];
    return Boolean((prev && prev.albumId === track.albumId) || (next && next.albumId === track.albumId));
  }

  private computeNormalizationDb(track: PlayerItem | null | undefined): number {
    if (!track || !this.dsp.settings.normalize) return 0;
    return normalizationGain(this.analysis.get(track.id), this.dsp.settings.targetLufs, {
      mode: this.dsp.settings.normalizeMode,
      sameAlbumSequence: this.isSameAlbumSequence(track),
    });
  }

  getState(): PlayerState {
    const track = this.queue[this.index] ?? null;
    const loaded = Boolean(this.element.getAttribute("src"));
    // Waiting to try a song again still counts as playing, so Pause stops it and the buttons don't flicker.
    const playing = loaded ? !this.element.paused : this.retryTimer !== undefined;
    const offset = this.context ? 0 : Math.max(0, this.index - 100);
    return {
      playing, loading: Boolean(this.starting) || loaded && !this.element.paused && !this.element.ended && this.element.readyState < 3,
      time: loaded ? Math.round(this.element.currentTime * 1000) || 0 : this.restoredTime,
      duration: loaded && Number.isFinite(this.element.duration) ? Math.round(this.element.duration * 1000) : track?.duration ?? 0,
      volume: Math.round(this.baseVolume * 100), shuffle: this.shuffle, repeat: this.repeat, track,
      queue: this.queue.slice(offset, offset + 1000), queueTotal: this.context?.total ?? this.queue.length, queueOffset: this.context?.offset ?? offset,
      dsp: this.dsp.settings, dspAvailable: typeof window !== "undefined" && Boolean(window.AudioContext), transitioning: this.transitioning,
      transitionDetail: this.transitionDetail,
      normalizationDb: this.computeNormalizationDb(track),
      playbackFormat: this.format, speed: this.rate, sing: this.singVoice, singCopy: this.singVoice === undefined ? undefined : this.hasSinger(this.element) ? "ready" : this.singHold ? "waiting" : this.singWorking ? "working" : undefined, earlier: this.earlier?.queue[this.earlier.index], sleepAt: this.sleepAt, slept: this.slept, failed: this.failed,
    };
  }

  /** Another device decides the songs and the pace. */
  get isFollowing() { return this.following; }

  /** The player as "Play here too" sees it, in seconds and as heard right now. */
  alongState() {
    const loaded = Boolean(this.element.getAttribute("src"));
    const track = this.queue[this.index];
    return {
      trackId: track?.id ?? null, nextId: this.queue[this.index + 1]?.id ?? null,
      position: loaded ? Math.max(0, this.element.currentTime - this.dsp.delay) : this.restoredTime / 1000,
      duration: loaded && Number.isFinite(this.element.duration) ? this.element.duration : (track?.duration ?? 0) / 1000,
      playing: loaded && !this.element.paused,
      loading: Boolean(this.starting) || this.retryTimer !== undefined || loaded && !this.element.paused && this.element.readyState < 3,
    };
  }

  /** Plays along with another device: its song and the next one, without crossfade or repeat. Without a start only the next song changes; null ends it. */
  async follow(tracks: PlayerItem[] | null, start?: { position: number; playing: boolean }) {
    this.following = tracks !== null;
    if (!tracks) { this.setSpeed(this.pace); return; }
    if (start) return this.execute({ action: "items", items: tracks, index: 0, position: start.position, paused: !start.playing, repeat: 0, shared: true });
    if (!this.shared) this.setAside();
    this.shared = true; this.setSpeed(1); this.cancelTransition();
    const entries = tracks.map((track) => ({ ...track, queueId: String(++this.sequence) }));
    this.context = undefined;
    this.queue = [...this.queue.slice(this.index, this.index + 1), ...entries]; this.index = 0;
    this.order = this.queue.map((track) => track.queueId!);
    this.emit();
  }

  private get pace() { return this.shared || this.following ? 1 : this.rate; }

  /** Nudges the speed to stay in step with another device. */
  setSpeed(speed: number) { for (const element of this.options.elements) element.playbackRate = speed; }

  getDeviceState(): DeviceState {
    const state = this.getState();
    return { playing: state.playing, time: state.time / 1000, duration: state.duration / 1000, volume: state.volume,
      trackId: state.track?.id ?? null, queue: this.queue.map((track) => track.id), currentIndex: this.index,
      queueContext: this.context ? { ...this.context, position: this.context.offset + this.index } : null,
      queueEntryIds: this.context ? this.queue.map((track) => track.queueId!) : null,
      shuffle: this.shuffle, repeat: this.repeat as 0 | 1 | 2, sleepAt: this.sleepAt };
  }

  private emit() {
    if (this.disposed) return;
    const state = this.getState();
    this.options.update(state);
    if (typeof navigator === "undefined" || !("mediaSession" in navigator)) return;
    if (state.track && this.mediaTrack !== state.track.queueId && typeof MediaMetadata !== "undefined") {
      navigator.mediaSession.metadata = new MediaMetadata({
        title: state.track.title, artist: state.track.artist, album: state.track.album,
        artwork: state.track.thumb ? [{ src: state.track.thumb }] : [],
      });
      this.mediaTrack = state.track.queueId;
    }
    navigator.mediaSession.playbackState = state.playing ? "playing" : "paused";
    if (navigator.mediaSession.setPositionState && state.duration > 0 && state.time <= state.duration) {
      navigator.mediaSession.setPositionState({ duration: state.duration / 1000, position: state.time / 1000, playbackRate: this.element.playbackRate || 1 });
    }
  }

  private restore() {
    const storage = this.storage;
    if (!storage) return;
    try {
      const saved = storage.getItem(this.storageKey);
      if (!saved) return;
      const snapshot = snapshotSchema.parse(JSON.parse(saved));
      const ids = new Set(snapshot.queue.map((track) => track.queueId));
      if ((snapshot.queue.length && snapshot.index >= snapshot.queue.length) || ids.size !== snapshot.queue.length ||
          snapshot.order.length !== ids.size || new Set(snapshot.order).size !== ids.size || snapshot.order.some((id) => !ids.has(id))) {
        throw new Error("The saved queue is inconsistent.");
      }
      this.queue = snapshot.queue.map((track) => ({ ...track, thumb: artworkPath(track.id) }));
      this.index = snapshot.index; this.order = snapshot.order;
      this.sequence = snapshot.queue.reduce((max, track) => Math.max(max, /^\d+$/.test(track.queueId) ? Number(track.queueId) : 0), 0);
      this.context = snapshot.context; this.contextRestored = Boolean(snapshot.context);
      this.shuffle = snapshot.shuffle; this.repeat = snapshot.repeat; this.restoredTime = snapshot.time;
      this.format = snapshot.format; this.rate = snapshot.speed;
      this.baseVolume = Math.max(0, Math.min(1, snapshot.volume / 100));
      this.applyVolume();
      this.dsp.settings = snapshot.dsp;
      if ((typeof window === "undefined" || !window.AudioContext) && (snapshot.dsp.enabled || snapshot.dsp.compressor || snapshot.dsp.crossfade > 0 || snapshot.dsp.normalize || snapshot.dsp.loudnessContour || snapshot.dsp.mono)) {
        this.dsp.settings = { ...defaultDsp, bands: [...defaultDsp.bands] };
        this.quiet(new Error("Saved sound settings are not supported in this browser."));
      }
    } catch (error) {
      this.quiet(error);
    }
  }

  persist() {
    if (!this.storage || this.disposed) return;
    const state = this.getState();
    try {
      this.storage.setItem(this.storageKey, JSON.stringify({
        version: 1, queue: this.queue, order: this.order, index: this.index, time: state.time,
        shuffle: this.shuffle, repeat: this.repeat, volume: Math.round((this.ownVolume ?? this.baseVolume) * 100), dsp: this.dsp.settings,
        format: this.format, speed: this.rate,
        ...(this.context ? { context: { ...this.context, position: this.context.offset + this.index } } : {}),
      }));
      this.lastSaved = Date.now(); this.saveFailed = false;
    } catch (error) {
      this.lastSaved = Date.now();
      // Saving is tried every few seconds; one report is enough.
      if (!this.saveFailed) this.quiet(error);
      this.saveFailed = true;
    }
  }

  private installMediaSession() {
    if (typeof navigator === "undefined" || !("mediaSession" in navigator)) return;
    const move = (command: PlayerCommand) => {
      if (this.options.media?.(command)) return;
      void this.execute(command).catch((error: unknown) => this.report(error));
    };
    const actions: Partial<Record<MediaSessionAction, MediaSessionActionHandler>> = {
      play: () => { if (!this.options.media?.({ action: "resume" })) void this.execute({ action: "toggle" }, true).catch((error: unknown) => this.report(error)); },
      pause: () => { if (!this.options.media?.({ action: "pause" })) this.pause(); },
      nexttrack: () => move({ action: "next" }),
      previoustrack: () => move({ action: "previous" }),
      seekto: (details) => { if (details.seekTime !== undefined) move({ action: "seek", value: details.seekTime * 1000 }); },
    };
    for (const [action, handler] of Object.entries(actions) as Array<[MediaSessionAction, MediaSessionActionHandler]>) {
      try {
        navigator.mediaSession.setActionHandler(action, handler);
        this.listeners.push(() => navigator.mediaSession.setActionHandler(action, null));
      } catch (error) { console.warn(`Media action ${action} is unavailable`, error); }
    }
  }

  private cancelTransition() {
    this.transitionGeneration++; clearTimeout(this.fadeTimer); clearTimeout(this.joinTimer);
    this.transitioning = false; this.transitionPending = false; this.prepared = undefined; this.failedPreload = undefined;
    for (const element of this.options.elements) if (element !== this.element) {
      element.pause(); element.removeAttribute("src"); element.load();
      this.releaseSource(element);
    }
    this.dsp.select(this.element);
  }

  /** The coming songs change: forgets the prepared one, but a fade that is already heard plays out. */
  private upcomingChanged() { if (!this.transitioning) this.cancelTransition(); }

  pause() {
    this.wantsPlay = false; clearTimeout(this.retryTimer); this.retryTimer = undefined;
    this.starting = undefined;
    this.request?.abort(); this.cancelTransition(); this.element.pause(); this.emit(); this.persist();
  }

  revoke(message: string) {
    this.pause();
    this.element.removeAttribute("src"); this.element.load(); this.restoredTime = 0;
    this.releaseSource(this.element);
    this.options.error(message); this.emit();
  }

  private seek(ms: number) {
    if (!Number.isFinite(ms)) throw new Error("Invalid seek position");
    this.cancelTransition();
    // An unloaded track reports no duration yet, so only clamp once the length is known.
    const duration = this.getState().duration;
    const target = Math.max(0, duration > 0 ? Math.min(ms, duration) : ms);
    this.startedAt = target / 1000; this.restoredTime = target;
    if (this.element.getAttribute("src")) this.element.currentTime = target / 1000;
    this.emit();
  }

  private async resume() {
    if (!this.queue[this.index]) throw new Error("Choose a song to start listening.");
    this.wantsPlay = true; this.slept = false; this.failed = false;
    if (this.contextRestored && this.context) {
      const request = this.request = new AbortController();
      const page = await fetchQueue(`/${this.context.id}?position=${this.context.position}`, undefined, request.signal, this.options.fetcher);
      request.signal.throwIfAborted(); this.applyPage(page); this.contextRestored = false;
    }
    if (!this.element.getAttribute("src")) return this.select(this.index, this.restoredTime);
    const generation = this.transitionGeneration;
    if (!this.speaker) await this.dsp.initialize();
    if (generation !== this.transitionGeneration || this.disposed) return;
    // Autoplay without a prior click (e.g. right after a reload) is refused by the browser; stay paused until the listener presses play.
    await this.playElement(this.element);
    this.emit();
  }

  private async playElement(element: HTMLAudioElement) {
    try { await element.play(); }
    catch (error) {
      // NotSupportedError is a broken song, which its "error" event already handles.
      if (!(error instanceof DOMException && ["NotAllowedError", "NotSupportedError"].includes(error.name))) throw error;
    }
  }

  private async select(index: number, time = 0, paused = false) {
    const track = this.queue[index];
    if (!track) throw new Error("This queue item is no longer available.");
    this.cancelTransition(); this.index = index; this.restoredTime = time; this.startedAt = time / 1000; this.failed = false;
    clearTimeout(this.retryTimer); this.retryTimer = undefined;
    this.wantsPlay = !paused;
    const generation = this.transitionGeneration;
    try { if (!await this.setSource(this.element, track, generation)) return; }
    catch (error) {
      // Play must not bring back the song before this one.
      if (generation === this.transitionGeneration) { this.unload(); this.emit(); }
      throw error;
    }
    this.analyze(track, this.element);
    if (time > 0) this.element.currentTime = Math.min(time, track.duration || time) / 1000;
    this.emit();
    if (!paused) await this.resume();
    this.emit();
    this.look();
  }

  private releaseSource(element: HTMLAudioElement) {
    const url = this.sources.get(element);
    if (url?.startsWith("blob:")) URL.revokeObjectURL(url);
    this.sources.delete(element);
  }

  private async setSource(element: HTMLAudioElement, track: PlayerItem, generation: number) {
    let url = `/api/player/audio/${track.id}${this.format === "mp3" ? "?format=mp3" : ""}`;
    // A speaker fetches the song itself, with a link of its own.
    if (element === this.speaker) Object.assign(element, { track });
    else try { if (await this.singable(track) === "ready") url = singFile(track.id); else if (this.options.source) url = await this.options.source(track, this.format); }
    catch (error) {
      if (generation !== this.transitionGeneration || this.disposed) return false;
      throw new Unavailable(error instanceof Error ? error.message : "This song isn’t available right now.");
    }
    if (generation !== this.transitionGeneration || this.disposed) {
      if (url.startsWith("blob:")) URL.revokeObjectURL(url);
      return false;
    }
    this.releaseSource(element);
    this.sources.set(element, url);
    this.dsp.separate(element, this.hasSinger(element));
    element.src = url;
    // Loading a song puts the speed back to its default.
    if (element !== this.speaker) element.defaultPlaybackRate = element.playbackRate = this.pace;
    return true;
  }

  private hasSinger(element: HTMLAudioElement) { return this.sources.get(element)?.startsWith("/api/player/sing/") ?? false; }

  /** Whether the server has this song with the singer apart; asks for it in Sing mode. */
  private async singable(track: PlayerItem): Promise<SingCopy> {
    if (this.singVoice === undefined || !this.copies || this.speaker || this.format !== "original") return "none";
    return this.copies.want(track.id);
  }

  /** While Sing is on: moves to the copy of this song once it is there, and has the next one made in time. */
  private async lookForCopy() {
    const track = this.queue[this.index];
    if (!track || this.disposed || this.swapping) return;
    if (!this.hasSinger(this.element)) {
      const state = await this.singable(track), working = state === "working" || state === "available";
      if (working !== this.singWorking) { this.singWorking = working; this.emit(); }
      if (track !== this.queue[this.index] || this.singVoice === undefined) return;
      if (this.singHold) {
        const late = Date.now() - this.singHold.since > SING_WAIT_MS;
        if (working && !late) return;
        this.endHold(late);
        return await this.start(() => state === "ready" ? this.select(this.index, this.getState().time) : this.resume());
      }
      if (working && this.mayHold(track)) {
        this.singHold = { track, since: Date.now() };
        this.element.pause(); this.emit(); return;
      }
      if (state === "ready" && track === this.queue[this.index] && !this.element.paused && !this.hasSinger(this.element)) await this.swap(track);
      if (working) return;
    }
    const next = this.queue[this.index + 1];
    if (next) await this.singable(next);
  }

  /** Only where someone can see why it is quiet, and only where this player decides. */
  private mayHold(track: PlayerItem) {
    return !this.element.paused && this.singSkip !== track.queueId && !this.following && !this.shared && !this.transitioning
      && this.element.duration - this.element.currentTime > 8 && (typeof document === "undefined" || document.visibilityState === "visible");
  }

  private endHold(skip: boolean) {
    const held = this.singHold;
    this.singHold = undefined;
    if (held && skip) this.singSkip = held.track.queueId;
    return held !== undefined;
  }

  private look() {
    if (this.singVoice !== undefined && this.copies) void this.lookForCopy().catch((error: unknown) => this.quiet(error));
  }

  /** Carries on with the copy on the other deck, at the same moment of the song. */
  private async swap(track: PlayerItem) {
    if (this.transitioning) return;
    const from = this.element, standby = this.options.elements.find((element) => element !== from)!;
    if (!(from.duration - from.currentTime > 8)) return;
    this.cancelTransition();
    const generation = this.transitionGeneration, stale = () => generation !== this.transitionGeneration || this.disposed || from.paused;
    this.swapping = this.transitionPending = true;
    try {
      if (!await this.setSource(standby, track, generation)) return;
      standby.preload = "auto"; standby.playbackRate = from.playbackRate; standby.load();
      let at = 0;
      for (let tries = 0; tries < 4; tries++) {
        // A little ahead, so it has loaded by the time the song gets there.
        at = from.currentTime + 1.5 * from.playbackRate + tries;
        standby.currentTime = at;
        while (!stale() && from.currentTime < at - .06 && (standby.readyState < 3 || standby.seeking)) await wait(50);
        if (stale()) return;
        if (standby.readyState >= 3 && !standby.seeking) break;
      }
      if (standby.readyState < 3) return;
      await this.dsp.initialize();
      await wait(Math.max(0, (at - from.currentTime) / from.playbackRate * 1000));
      if (stale()) return;
      this.analyze(track, from);
      this.dsp.normalize(standby, this.computeNormalizationDb(track));
      await standby.play();
      if (stale()) return;
      this.dsp.fade(from, standby, .15);
      this.element = standby; this.singWorking = false; this.emit();
      this.fadeTimer = setTimeout(() => {
        from.pause(); from.removeAttribute("src"); from.load(); this.releaseSource(from);
        this.transitionPending = false; this.dsp.select(this.element);
      }, 200);
    } catch (error) { this.copies?.forget(track.id); this.quiet(error); }
    finally {
      this.swapping = false;
      if (this.element !== standby && generation === this.transitionGeneration) this.cancelTransition();
    }
  }

  private analyze(track: PlayerItem, element: HTMLAudioElement) {
    const apply = () => {
      const current = element === this.element ? this.queue[this.index] : this.queue.find((item) => item.queueId === this.prepared);
      if (current?.id === track.id) this.dsp.normalize(element, this.computeNormalizationDb(track));
    };
    if (this.analysis.has(track.id) && Date.now() - (this.analysisChecked.get(track.id) ?? 0) < (this.analysis.get(track.id) ? 1800_000 : 60_000)) { apply(); return; }
    this.dsp.normalize(element, 0);
    if (this.options.analysis) {
      this.analysis.set(track.id, null);
      this.analysisChecked.set(track.id, Date.now());
      void this.options.analysis(track.id).then((value) => {
        if (this.disposed) return;
        this.analysis.set(track.id, value); apply(); this.emit();
      }).catch((error: unknown) => this.quiet(error));
    }
  }

  /** Repeat, which waits while a Jam or another device decides the songs. */
  private get looping() { return this.shared ? 0 : this.repeat; }

  private async next(ended = false) {
    // The timer ends with this song: the next one is ready, but waits for Play.
    const paused = ended && this.sleepAt === END_OF_SONG;
    if (paused) { this.sleepAt = null; this.slept = true; }
    this.wantsPlay = !paused;
    if (ended && this.looping === 1) return this.select(this.index, 0, paused);
    if (this.context) {
      const absolute = this.context.offset + this.index + 1;
      if (absolute < this.context.total) await this.hydrate(absolute);
      else if (this.repeat === 2) { await this.hydrate(0); return this.onward(0, 0, paused); }
      else { this.pause(); return; }
    }
    const next = this.index + 1;
    const target = next < this.queue.length ? next : this.looping === 2 && this.queue.length ? 0 : -1;
    const standby = this.options.elements.find((element) => element !== this.element)!;
    if (ended && !paused && target >= 0 && this.prepared === this.queue[target]?.queueId && standby.readyState >= 3) {
      const previous = this.element, generation = ++this.transitionGeneration;
      this.element = standby; this.index = target; this.prepared = undefined; this.restoredTime = 0;
      this.transitionPending = false; this.failedPreload = undefined;
      this.dsp.select(standby);
      previous.pause(); previous.removeAttribute("src"); previous.load(); this.releaseSource(previous);
      await this.dsp.initialize();
      if (generation !== this.transitionGeneration || this.disposed) return;
      this.startedAt = standby.currentTime;
      await this.playElement(standby); this.emit(); this.persist(); return;
    }
    if (next < this.queue.length || (this.looping === 2 && !this.context && this.queue.length)) return this.onward(next, 0, paused);
    this.pause();
  }

  private async transition() {
    const settings = this.shared ? { ...this.dsp.settings, crossfade: 0, fadeMode: "off" as const } : this.dsp.settings;
    const maxSeconds = settings.crossfade, remaining = this.element.duration - this.element.currentTime;
    if (this.speaker || this.transitioning || this.transitionPending || this.element.paused || this.looping === 1 || this.sleepAt === END_OF_SONG ||
        !Number.isFinite(remaining) || remaining <= 0) return;
    if (this.context && this.index + 1 === this.queue.length && this.context.offset + this.index + 1 < this.context.total) {
      // This runs several times a second, so an unanswered page is not asked for again at once.
      if (this.windowLoad || Date.now() < this.pageRetryAt) return;
      try { await this.hydrate(this.context.offset + this.index + 1); }
      catch (error) {
        if (!(error instanceof DOMException && error.name === "AbortError")) this.pageRetryAt = Date.now() + PAGE_RETRY_MS;
        throw error;
      }
    }
    const index = this.index + 1 < this.queue.length ? this.index + 1 : !this.context && this.looping === 2 ? 0 : -1;
    if (index < 0 || index === this.index) return;
    const track = this.queue[index]!, standby = this.options.elements.find((element) => element !== this.element)!;
    const current = this.queue[this.index]!;
    const plan = smartTransition({ from: current, to: track, outgoing: this.analysis.get(current.id), incoming: this.analysis.get(track.id),
      settings, shuffled: this.shuffle, outgoingDuration: this.element.duration });
    this.transitionDetail = plan.reason;
    const seconds = plan.seconds, untilBoundary = plan.endAt - this.element.currentTime;
    if (untilBoundary > maxSeconds + 20) return;
    if (this.failedPreload === track.queueId) return;
    const generation = this.transitionGeneration, from = this.element;
    this.transitionPending = true;
    try {
      if (this.prepared !== track.queueId) {
        if (!await this.setSource(standby, track, generation)) return;
        standby.preload = "auto"; standby.load(); this.prepared = track.queueId; this.analyze(track, standby);
      }
      if (!seconds && remaining < .6 && standby.readyState >= 3) {
        clearTimeout(this.joinTimer);
        this.joinTimer = setTimeout(() => void this.join(standby, index), Math.max(0, remaining / this.pace * 1000 - JOIN_LEAD_MS));
      }
      if (!seconds || untilBoundary > seconds || standby.readyState < 3) return;
      await this.dsp.initialize();
      if (generation !== this.transitionGeneration || this.disposed) return;
      if (plan.skipIntro > 0) standby.currentTime = plan.skipIntro;
      await standby.play();
      if (generation !== this.transitionGeneration || this.disposed) { standby.pause(); return; }
      const duration = Math.max(.05, Math.min(seconds, remaining, (standby.duration || seconds * 2) / 2)) / this.pace;
      this.dsp.fade(from, standby, duration);
      this.element = standby; this.index = index; this.prepared = undefined; this.transitioning = true; this.startedAt = plan.skipIntro; this.restoredTime = 0;
      this.emit();
      this.fadeTimer = setTimeout(() => {
        from.pause(); from.removeAttribute("src"); from.load();
        this.releaseSource(from);
        this.transitioning = false; this.dsp.select(this.element); this.emit();
      }, duration * 1000);
    } catch (error) {
      if (generation === this.transitionGeneration) {
        standby.pause(); this.transitioning = false; this.dsp.select(this.element);
        this.failedPreload = track.queueId;
        throw new Error(`Smooth transition failed: ${error instanceof Error ? error.message : "Try standard playback."}`);
      }
    } finally { if (generation === this.transitionGeneration) this.transitionPending = false; }
  }

  /** Without a fade, starts the next song as this one's last sound plays; waiting for "ended" would leave a gap. */
  private async join(standby: HTMLAudioElement, index: number) {
    const from = this.element, generation = this.transitionGeneration;
    if (this.disposed || from.paused || this.sleepAt === END_OF_SONG || this.prepared !== this.queue[index]?.queueId) return;
    // The song stopped to load its last moment, so it is not over yet.
    if (from.duration - from.currentTime > .2) return;
    this.dsp.join(standby);
    // Refused: "ended" starts it the ordinary way.
    try { await standby.play(); } catch { return; }
    if (generation !== this.transitionGeneration || this.disposed) { if (standby !== this.element) standby.pause(); return; }
    this.settle();
    this.element = standby; this.index = index; this.prepared = undefined; this.restoredTime = 0; this.startedAt = 0;
    this.transitionPending = true;
    this.fadeTimer = setTimeout(() => {
      from.pause(); from.removeAttribute("src"); from.load(); this.releaseSource(from);
      this.transitionPending = false; this.dsp.select(this.element);
    }, 250);
    this.emit(); this.persist();
  }

  private applyPage(page: QueuePage, preserve?: string) {
    this.contextRestored = false;
    this.context = page.context; this.queue = page.items; this.order = this.queue.map((track) => track.queueId!);
    this.shuffle = page.context.shuffle;
    const retained = preserve ? this.queue.findIndex((track) => track.queueId === preserve) : -1;
    this.index = retained >= 0 ? retained : Math.max(0, page.context.position - page.context.offset);
  }

  /** Keeps the queue that is about to be replaced. */
  private setAside(back = false) {
    const brief = Date.now() - this.queueSince < BRIEF_QUEUE_MS, own = !this.shared && Boolean(this.queue[this.index]);
    if (back && (brief || !own)) this.earlier = undefined;
    else if (own && (back || !(brief && this.earlier))) {
      this.earlier = { queue: this.queue, order: this.order, index: this.index, time: this.getState().time, shuffle: this.shuffle,
        context: this.context && { ...this.context, position: this.context.offset + this.index } };
    }
    this.queueSince = Date.now(); this.shared = false;
  }

  private async hydrate(position: number): Promise<number> {
    if (!this.context) return position;
    // Restored metadata must be revalidated before selection, not later during resume.
    if (!this.contextRestored && position >= this.context.offset && position < this.context.offset + this.queue.length) return position - this.context.offset;
    if (this.windowLoad) {
      const id = this.context.id, generation = this.transitionGeneration;
      try { await this.windowLoad; }
      catch (error) { if (!(error instanceof DOMException && error.name === "AbortError")) throw error; }
      if (this.disposed || this.context?.id !== id || generation !== this.transitionGeneration) throw new DOMException("Queue selection changed", "AbortError");
      return this.hydrate(position);
    }
    const id = this.context.id, revision = this.context.revision, current = this.queue[this.index]?.queueId;
    const request = this.request = new AbortController();
    const work = (async () => {
      const page = await fetchQueue(`/${id}?position=${position}`, undefined, request.signal, this.options.fetcher);
      request.signal.throwIfAborted();
      if (this.disposed || this.context?.id !== id) throw new DOMException("Queue selection changed", "AbortError");
      if (page.context.revision !== revision) throw new Error("This queue changed on another device. Select the collection again before continuing.");
      this.applyPage(page, current); this.emit();
      return position - page.context.offset;
    })();
    this.windowLoad = work;
    try { return await work; } finally { this.windowLoad = undefined; }
  }

  private async editContext(edit: QueueEdit) {
    const context = this.context!, current = this.queue[this.index], state = this.getState();
    if (!current) throw new Error("Choose a song before editing the queue.");
    this.upcomingChanged();
    const generation = this.transitionGeneration, request = this.request = new AbortController();
    const page = await fetchQueue(`/${context.id}`, { revision: context.revision, currentId: current.queueId, edit }, request.signal, this.options.fetcher);
    request.signal.throwIfAborted();
    if (generation !== this.transitionGeneration) throw new DOMException("Playback changed during queue editing", "AbortError");
    this.applyPage(page);
    if (edit.action === "clear") this.cleared = page.cleared;
    if (!page.items.length) {
      this.pause(); this.context = undefined; this.restoredTime = 0; this.element.removeAttribute("src"); this.element.load(); this.releaseSource(this.element);
    } else if (this.queue[this.index]!.queueId !== current.queueId) await this.select(this.index, 0, !state.playing);
  }

  /** Reports the player as loading from the press until the song plays, including the queue request before any audio. */
  private async start(work: () => Promise<void>) {
    const mine = this.starting = Symbol();
    this.emit();
    try { await work(); }
    finally { if (this.starting === mine) { this.starting = undefined; this.emit(); } }
  }

  execute(command: PlayerCommand, forcePlay = false): Promise<void> {
    const starts = command.action === "toggle" ? forcePlay || !this.getState().playing : STARTS_SONG.has(command.action);
    return starts ? this.start(() => this.run(command, forcePlay)) : this.run(command, forcePlay);
  }

  private async run(command: PlayerCommand, forcePlay: boolean): Promise<void> {
    if (this.disposed) throw new Error("The player has closed.");
    if (!["state", "volume", "speed", "sing", "sleep", "dsp"].includes(command.action)) this.request?.abort();
    // A new choice starts with a clean slate and ends any wait to try the last song again.
    if (["context", "items", "collection", "play", "skip", "next", "previous", "resume", "toggle", "back"].includes(command.action) && !(command.action === "toggle" && this.retryTimer)) this.settle();
    if (["context", "items", "collection", "play", "pause", "skip", "next", "previous", "resume", "toggle", "back", "format"].includes(command.action)) this.endHold(true);
    if (["context", "items", "collection", "play", "back"].includes(command.action)) this.cleared = undefined;
    if (this.context && ["shuffle", "mix", "clear", "restore", "remove", "move", "add-to-queue", "next-in-queue"].includes(command.action)) {
      if (command.action === "shuffle") await this.editContext({ action: "shuffle", enabled: !this.shuffle });
      else if (command.action === "mix") await this.editContext({ action: "shuffle", enabled: true, mode: "mix" });
      else if (command.action === "clear") await this.editContext({ action: "clear" });
      else if (command.action === "restore") {
        const from = this.cleared;
        if (typeof from !== "string") throw new Error("Those songs can’t be brought back any more.");
        await this.editContext({ action: "restore", from }); this.cleared = undefined;
      }
      else if (command.action === "remove") await this.editContext({ action: "remove", entryId: command.queueId });
      else if (command.action === "move") await this.editContext({ action: "move", entryId: command.queueId, before: command.before, after: command.after });
      else if (command.action === "add-to-queue" || command.action === "next-in-queue") {
        const next = command.action === "next-in-queue";
        await this.editContext(command.item.type === "track"
          ? { action: "append", trackIds: [command.item.id], next }
          : { action: "append-collection", collection: itemCollection(command.item), next });
      }
      this.emit(); this.persist(); return;
    }
    switch (command.action) {
      case "context": {
        this.cancelTransition();
        const request = this.request = new AbortController();
        const page = await fetchQueue(`/${command.context.id}?position=${command.context.position}`, undefined, request.signal, this.options.fetcher);
        request.signal.throwIfAborted();
        this.applyPage(page); this.shared = false; this.repeat = command.repeat;
        await this.select(this.index, command.position, command.paused);
        break;
      }
      case "items": {
        if (command.items.length > 50_000) throw new Error("A queue can contain at most 50,000 downloaded songs.");
        if (!command.items.length) {
          this.pause(); this.context = undefined; this.contextRestored = false; this.shared = false; this.queue = []; this.order = []; this.index = 0; this.restoredTime = 0;
          this.element.removeAttribute("src"); this.element.load(); this.releaseSource(this.element); break;
        }
        const items = command.items.map((item) => playerItemSchema.extend({ id: z.uuid(), type: z.literal("track") }).parse(item));
        const index = command.index ?? 0;
        if (!Number.isSafeInteger(index) || index < 0 || index >= items.length) throw new Error("Invalid queue position.");
        if (command.position !== undefined && (!Number.isFinite(command.position) || command.position < 0)) throw new Error("Invalid playback position.");
        if (command.repeat !== undefined && ![0, 1, 2].includes(command.repeat)) throw new Error("Invalid repeat mode.");
        // A queue moved here from another device comes with its position, and isn't a tap to take back.
        if (command.shared ? !this.shared : command.position === undefined) this.setAside();
        this.shared = Boolean(command.shared); this.context = undefined; this.contextRestored = false;
        this.queue = items.map((item) => ({ ...item, queueId: String(++this.sequence) }));
        this.order = this.queue.map((item) => item.queueId!);
        this.shuffle = command.shuffle ?? false; this.repeat = command.repeat ?? this.repeat;
        await this.select(index, command.position, command.paused);
        break;
      }
      case "back": {
        const held = this.earlier;
        if (!held) throw new Error("That queue isn’t here any more.");
        let page: QueuePage | undefined;
        if (held.context) {
          const request = this.request = new AbortController();
          try { page = await fetchQueue(`/${held.context.id}?position=${held.context.position}`, undefined, request.signal, this.options.fetcher); }
          // Offline, or the server let the queue go: the songs loaded here still play.
          catch (error) { this.quiet(error); }
          request.signal.throwIfAborted();
        }
        this.setAside(true); this.cancelTransition();
        this.queue = held.queue; this.order = held.order; this.index = held.index; this.shuffle = held.shuffle;
        this.context = undefined; this.contextRestored = false;
        if (page?.items.length) this.applyPage(page, held.queue[held.index]!.queueId);
        await this.select(this.index, held.time);
        break;
      }
      case "pause": this.pause(); break;
      case "resume": await this.resume(); break;
      case "format": {
        const state = this.getState(); this.format = command.format;
        if (state.track) await this.select(this.index, state.time, !state.playing);
        break;
      }
      case "collection":
      case "play":
      case "next-in-queue":
      case "add-to-queue": {
        const request = this.request = new AbortController();
        // Tracks without an album (Jam queue entries) are queued as given instead of resolved through a collection.
        const direct = (command.action === "add-to-queue" || command.action === "next-in-queue") && command.item.type === "track" && !command.item.albumId
          ? [playerItemSchema.extend({ id: z.uuid(), type: z.literal("track") }).parse(command.item)] : null;
        const collection = direct ? undefined : command.action === "collection" ? command.collection : itemCollection(command.item);
        if (collection && (command.action === "collection" || command.action === "play")) {
          const page = await fetchQueue("", { collection, shuffle: Boolean(command.shuffle), ...(command.action === "collection" && command.mix ? { shuffleMode: "mix" } : {}),
            trackId: command.action === "collection" ? command.id : command.item.type === "track" ? command.item.id : undefined,
            occurrenceId: command.action === "collection" ? command.occurrenceId : command.item.occurrenceId,
          }, request.signal, this.options.fetcher);
          request.signal.throwIfAborted();
          this.setAside(); this.cancelTransition(); this.applyPage(page);
          await this.select(this.index);
          break;
        }
        const all = direct ?? await loadCollection(collection!, request.signal, this.options.fetcher);
        request.signal.throwIfAborted();
        const item = command.action === "collection" ? undefined : command.item;
        const rows = item?.type === "track" ? all.filter((track) => track.id === item.id) : all;
        if (!rows.length) throw new Error("No downloaded tracks are available for this selection.");
        const entries = rows.map((track) => ({ ...track, queueId: String(++this.sequence) }));
        this.upcomingChanged();
        const current = this.queue[this.index], at = command.action === "next-in-queue" ? this.index + 1 : this.queue.length;
        this.queue.splice(at, 0, ...entries);
        const originalAt = command.action === "next-in-queue" && current ? this.order.indexOf(current.queueId!) + 1 : this.order.length;
        this.order.splice(originalAt, 0, ...entries.map((track) => track.queueId));
        if (!current) await this.select(0, 0, true);
        request.signal.throwIfAborted();
        break;
      }
      case "toggle": if (forcePlay || !this.getState().playing) await this.resume(); else this.pause(); break;
      case "next": await this.next(); break;
      case "previous":
        if (this.getState().time > 3000) this.seek(0);
        else if (this.context) {
          const current = this.context.offset + this.index;
          const position = current > 0 ? current - 1 : this.repeat === 2 ? this.context.total - 1 : 0;
          await this.select(await this.hydrate(position));
        } else await this.select(this.index > 0 ? this.index - 1 : this.repeat === 2 ? this.queue.length - 1 : 0);
        break;
      case "seek": this.seek(command.value); break;
      case "volume":
        if (!Number.isFinite(command.value)) throw new Error("Invalid volume");
        this.baseVolume = Math.max(0, Math.min(1, command.value / 100));
        if (this.speaker) this.speaker.volume = this.baseVolume;
        else this.applyVolume();
        break;
      case "speed":
        this.rate = Math.max(.5, Math.min(2, command.value || 1));
        for (const element of this.options.elements) element.defaultPlaybackRate = element.playbackRate = this.pace;
        break;
      case "sleep": this.sleepUntil(sleepTime(command.value)); break;
      case "sing": {
        const value = command.value === null ? undefined : Math.max(0, Math.min(100, command.value));
        if (Number.isNaN(value)) throw new Error("Invalid voice level");
        const before = this.singVoice;
        this.singVoice = value; this.emit();
        clearInterval(this.singTimer);
        if (value === undefined) {
          this.singWorking = false; this.singSkip = undefined;
          if (this.endHold(false)) await this.resume();
        }
        else if (this.copies) {
          this.singTimer = setInterval(() => this.look(), SING_LOOK_MS);
          if (before === undefined) this.look();
        }
        // Without the audio thread (an old browser, or plain HTTP) only a song with the singer apart can do this.
        if (typeof AudioWorkletNode === "undefined" && !this.hasSinger(this.element)) break;
        try { await this.dsp.sing((value ?? 100) / 100); }
        catch (error) { if (before === undefined) this.singVoice = undefined; this.emit(); throw error; }
        break;
      }
      case "repeat": this.upcomingChanged(); this.repeat = (this.repeat + 1) % 3; break;
      case "shuffle": {
        const current = this.queue[this.index];
        this.upcomingChanged(); this.shuffle = !this.shuffle;
        const positions = new Map(this.order.map((id, i) => [id, i]));
        this.queue = this.shuffle ? [...this.queue.slice(0, this.index + 1), ...(getShuffleMode() === "spread" ? spreadShuffled(this.queue.slice(this.index + 1), (track) => track.artist ?? "") : shuffled(this.queue.slice(this.index + 1)))]
          : this.queue.slice().sort((a, b) => positions.get(a.queueId!)! - positions.get(b.queueId!)!);
        this.index = Math.max(0, this.queue.indexOf(current!));
        break;
      }
      case "mix": {
        const request = this.request = new AbortController();
        const ids = await mixOrder(this.queue.slice(this.index), async (path, body) => {
          const response = await (this.options.fetcher ?? fetch)(path, { method: "POST", cache: "no-store", credentials: "same-origin", signal: request.signal,
            headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
          if (!response.ok) throw new Error("Couldn’t mix these songs. Try again.");
          return response.json();
        });
        request.signal.throwIfAborted();
        this.upcomingChanged(); this.shuffle = true;
        this.queue = [...this.queue.slice(0, this.index + 1), ...inOrder(this.queue.slice(this.index + 1), ids.slice(1))];
        break;
      }
      case "clear": {
        this.upcomingChanged(); this.cleared = this.queue.slice(this.index + 1); this.queue = this.queue.slice(0, this.index + 1);
        const remaining = new Set(this.queue.map((track) => track.queueId));
        this.order = this.order.filter((id) => remaining.has(id)); break;
      }
      case "restore": {
        const songs = this.cleared;
        if (!Array.isArray(songs)) throw new Error("Those songs can’t be brought back any more.");
        this.upcomingChanged(); this.cleared = undefined; this.queue.splice(this.index + 1, 0, ...songs);
        this.order.splice(this.order.indexOf(this.queue[this.index]!.queueId!) + 1, 0, ...songs.map((song) => song.queueId!));
        break;
      }
      case "skip": {
        const index = this.queue.findIndex((track) => track.queueId === command.queueId);
        if (index < 0) throw new Error("This queue item is no longer available.");
        await this.select(index); break;
      }
      case "remove": {
        const index = this.queue.findIndex((track) => track.queueId === command.queueId);
        if (index < 0) throw new Error("This queue item is no longer available.");
        const current = this.queue[this.index], paused = !this.getState().playing;
        this.upcomingChanged(); this.queue.splice(index, 1); this.order = this.order.filter((id) => id !== command.queueId);
        if (!this.queue.length) {
          this.element.pause(); this.element.removeAttribute("src"); this.element.load(); this.index = 0; this.restoredTime = 0;
        } else if (index === this.index) await this.select(Math.min(index, this.queue.length - 1), 0, paused);
        else this.index = this.queue.indexOf(current!);
        break;
      }
      case "move": {
        const from = this.queue.findIndex((track) => track.queueId === command.queueId);
        const to = this.queue.findIndex((track) => track.queueId === command.before);
        if (from <= this.index || to <= this.index) throw new Error("Only upcoming songs can be reordered.");
        if (from === to) break;
        const target = this.queue[to]!;
        this.upcomingChanged();
        const [track] = this.queue.splice(from, 1);
        this.queue.splice(this.queue.indexOf(target) + (command.after ? 1 : 0), 0, track!); this.order = this.queue.map((item) => item.queueId!);
        break;
      }
      case "dsp": {
        this.cancelTransition(); await this.dsp.configure(command.settings);
        this.transitionDetail = command.settings.fadeMode === "off" || !command.settings.crossfade ? "Transitions off"
          : command.settings.fadeMode === "smart" ? "Smart Fades · waiting for the next track boundary" : "Fixed equal-power crossfade";
        const track = this.queue[this.index];
        if (track) this.dsp.normalize(this.element, this.computeNormalizationDb(track));
        break;
      }
      case "state": break;
    }
    this.emit(); this.persist();
  }

  /** Temporarily scales output (DJ voice-over) without changing the volume the listener chose. */
  duck(factor: number) {
    if (this.speaker) return;
    this.duckFactor = Math.max(.05, Math.min(1, factor));
    this.applyVolume();
  }

  /** This tab's own loudness. A speaker reports its volume back, so nothing is faded there. */
  private applyVolume() {
    const level = Math.max(0, Math.min(1, this.baseVolume * this.duckFactor * sleepVolume(this.sleepAt)));
    for (const element of this.options.elements) element.volume = level;
  }

  /** Stops the music at a time, at the END_OF_SONG, or never (null). Forgotten when the page closes. */
  sleepUntil(at: number | null) {
    this.sleepAt = at; this.slept = false;
    this.sleepTick(); this.emit();
  }

  private sleepTick() {
    clearTimeout(this.sleepTimer);
    const left = sleepLeft(this.sleepAt);
    if (left <= 0) {
      this.sleepAt = null; this.slept = true;
      this.pause();
    } else if (Number.isFinite(left)) this.sleepTimer = setTimeout(() => this.sleepTick(), left > SLEEP_FADE_MS ? left - SLEEP_FADE_MS : 100);
    this.applyVolume();
  }

  dispose() {
    this.persist(); this.request?.abort(); this.disposed = true; clearTimeout(this.retryTimer); clearTimeout(this.sleepTimer); clearInterval(this.singTimer);
    this.listeners.forEach((remove) => remove()); this.cancelTransition();
    for (const element of this.options.elements) { element.pause(); element.removeAttribute("src"); element.load(); this.releaseSource(element); }
    this.dsp.dispose();
  }
}
