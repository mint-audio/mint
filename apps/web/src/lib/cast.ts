import { useSyncExternalStore } from "react";
import type { NativePlayer } from "./native-player";
import type { PlayerItem } from "./player-protocol";

// Speakers and TVs. Chrome and Edge reach Google Cast ones through Google's own script, loaded only once the Devices
// list is opened; the speaker then fetches each song itself with a short-lived link. Safari sends its own sound over AirPlay.

/** The few parts of Google's sender library used here. */
type CastMedia = { playerState: string; idleReason: string | null; getEstimatedTime(): number; media?: { duration?: number | null }; addUpdateListener(listener: (alive: boolean) => void): void;
  play(request: unknown, done: () => void, failed: () => void): void; pause(request: unknown, done: () => void, failed: () => void): void; seek(request: unknown, done: () => void, failed: () => void): void };
type CastSession = { getCastDevice(): { friendlyName: string }; getVolume(): number; setVolume(level: number): Promise<unknown>; loadMedia(request: unknown): Promise<unknown>; getMediaSession(): CastMedia | null };
type CastContext = { setOptions(options: object): void; requestSession(): Promise<unknown>; getCurrentSession(): CastSession | null; endCurrentSession(stop: boolean): void;
  getCastState(): string; addEventListener(name: string, listener: (event: { sessionState?: string }) => void): void };
type CastWindow = Window & {
  __onGCastApiAvailable?: (available: boolean) => void;
  cast?: { framework: { CastContext: { getInstance(): CastContext } } };
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  chrome?: { cast?: any };
};
type AirPlayElement = HTMLAudioElement & { webkitShowPlaybackTargetPicker?: () => void };

const SCRIPT = "https://www.gstatic.com/cv/js/sender/v1/cast_sender.js?loadCastFramework=1";

export type CastState = { /** What can be offered here. */ kind: "cast" | "airplay" | null; /** The speaker that plays now. */ speaker: string | null };
let state: CastState = { kind: null, speaker: null };
let player: NativePlayer | null = null, report: (message: string) => void = () => {}, context: CastContext | null = null, loading = false;
const listeners = new Set<() => void>();
const set = (next: Partial<CastState>) => { state = { ...state, ...next }; listeners.forEach((listener) => listener()); };
export const useCast = () => useSyncExternalStore((listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; }, () => state, () => state);

export async function castLink(trackId: string, mp3: boolean) {
  const response = await fetch(`/api/player/cast/${trackId}`, { method: "POST", cache: "no-store" });
  const body = await response.json().catch(() => ({})) as { path?: string; type?: string; error?: string };
  if (!response.ok || !body.path) throw new Error(body.error ?? "This song can’t play on a speaker.");
  return { url: new URL(body.path, location.origin).href + (mp3 ? "?format=mp3" : ""), type: mp3 ? "audio/mpeg" : body.type ?? "audio/mpeg" };
}

/** The speaker as an audio element, so the player treats it like its own. */
export class CastElement extends EventTarget {
  track: PlayerItem | null = null;
  preload = ""; playbackRate = 1; error: MediaError | null = null; ended = false;
  private url = ""; private start = 0; private last = 0; private level: number; private wants = false;
  private turn = 0; private media: CastMedia | null = null; private tick?: ReturnType<typeof setInterval>;
  /** Songs this speaker could not play as they are. */
  private failed = new Set<string>(); private worked = false;
  /** `unreachable` hears that the speaker can't fetch anything from this server. */
  constructor(private session: CastSession, private unreachable: () => void = () => {}, private link = castLink) { super(); this.level = session.getVolume(); }

  get src() { return this.url; }
  set src(url: string) { this.unload(); this.url = url; }
  getAttribute(name: string) { return name === "src" ? this.url || null : null; }
  removeAttribute() { this.unload(); this.url = ""; }
  load() { /* A song is sent when it should play. */ }
  get paused() { return !this.wants; }
  get duration() { return this.media?.media?.duration ?? NaN; }
  get readyState() { return this.media && this.media.playerState !== "BUFFERING" ? 4 : 0; }
  get currentTime() { return this.media ? this.media.getEstimatedTime() : this.start; }
  set currentTime(seconds: number) {
    this.start = seconds;
    if (this.media) {
      const request = new (window as CastWindow).chrome!.cast.media.SeekRequest();
      request.currentTime = seconds;
      this.media.seek(request, () => this.say("seeked"), () => this.say("seeked"));
    }
  }
  get volume() { return this.level; }
  set volume(level: number) { if (Math.abs(level - this.level) < 0.005) return; this.level = level; void this.session.setVolume(level).catch(() => {}); }

  private say(name: string) { this.dispatchEvent(new Event(name)); }
  private unload() { this.turn++; this.media = null; this.start = 0; this.ended = false; this.error = null; this.wants = false; clearInterval(this.tick); }
  heardVolume(level: number) { if (Math.abs(level - this.level) >= 0.005) { this.level = level; this.say("volumechange"); } }

  async play() {
    if (this.wants) return;
    this.wants = true; this.ended = false;
    if (this.media) { this.media.play(null, () => {}, () => this.broke()); this.say("playing"); return; }
    const turn = ++this.turn, track = this.track;
    if (!track) return;
    this.say("waiting");
    try {
      const { url, type } = await this.link(track.id, this.failed.has(track.id));
      if (turn !== this.turn) return;
      const { media } = (window as CastWindow).chrome!.cast;
      const info = new media.MediaInfo(url, type), details = info.metadata = new media.MusicTrackMediaMetadata();
      details.title = track.title; details.artist = track.artist; details.albumName = track.album;
      if (track.thumb) details.images = [{ url: new URL(track.thumb, location.origin).href }];
      const request = new media.LoadRequest(info);
      request.currentTime = this.start; request.autoplay = this.wants;
      const refused = await this.session.loadMedia(request);
      if (turn !== this.turn) return;
      const playing = refused ? null : this.session.getMediaSession();
      if (!playing) throw new Error("The speaker refused the song.");
      this.media = playing;
      playing.addUpdateListener(() => { if (turn === this.turn) this.heard(); });
      this.tick = setInterval(() => { if (this.wants) { this.last = this.currentTime; this.say("timeupdate"); } }, 500);
      // Pause may have been pressed while it loaded, or another spot chosen.
      if (this.start !== request.currentTime) this.currentTime = this.start;
      if (!this.wants) playing.pause(null, () => {}, () => {});
      this.say("durationchange"); this.heard();
    } catch { if (turn === this.turn) this.broke(); }
  }

  pause() {
    if (!this.wants) return;
    this.wants = false;
    this.media?.pause(null, () => {}, () => {});
    this.say("pause");
  }

  private heard() {
    const { playerState, idleReason } = this.media!;
    if (playerState === "IDLE") {
      if (idleReason === "FINISHED") { clearInterval(this.tick); this.wants = false; this.ended = true; this.say("ended"); }
      else if (idleReason === "ERROR") this.broke();
      else if (idleReason) {
        // Something else took the speaker. Play sends the song again.
        clearInterval(this.tick); this.start = this.last; this.media = null; this.wants = false; this.say("pause");
      }
      return;
    }
    this.last = this.currentTime;
    if (playerState === "PLAYING") this.worked = true;
    // Someone used the speaker itself, or its app.
    const paused = playerState === "PAUSED";
    if (paused !== this.paused && playerState !== "BUFFERING") { this.wants = !paused; this.say(paused ? "pause" : "playing"); }
    else this.say("timeupdate");
  }

  private broke() {
    clearInterval(this.tick);
    const again = !!this.track && this.failed.has(this.track.id);
    if (this.track) this.failed.add(this.track.id);
    if (again && !this.worked) return this.unreachable();
    this.error = { code: 4, message: "The speaker could not play this song." } as MediaError;
    this.say("error");
  }
}

/** Gives the speaker the music of this tab's player. */
export function attachCast(next: NativePlayer, error: (message: string) => void) {
  player = next; report = error;
  return () => { if (player !== next) return; player = null; if (state.speaker) stopCasting(); };
}

/** Finds out whether this browser can reach speakers. Nothing is loaded before the Devices list is opened. */
export function prepareCast() {
  if (state.kind || loading || typeof window === "undefined") return;
  const view = window as CastWindow;
  if ("WebKitPlaybackTargetAvailabilityEvent" in view) return set({ kind: "airplay" });
  if (!view.chrome || !view.isSecureContext) return;
  loading = true;
  view.__onGCastApiAvailable = (available) => {
    loading = false;
    const api = view.chrome?.cast;
    if (!available || !api || !view.cast) return;
    context = view.cast.framework.CastContext.getInstance();
    context.setOptions({ receiverApplicationId: api.media.DEFAULT_MEDIA_RECEIVER_APP_ID, autoJoinPolicy: api.AutoJoinPolicy.PAGE_SCOPED });
    const offer = () => set({ kind: context!.getCastState() === "NO_DEVICES_AVAILABLE" && !state.speaker ? null : "cast" });
    context.addEventListener("caststatechanged", offer);
    let element: CastElement | null = null;
    context.addEventListener("sessionstatechanged", ({ sessionState }) => {
      const session = context!.getCurrentSession();
      if ((sessionState === "SESSION_STARTED" || sessionState === "SESSION_RESUMED") && session && player) {
        const name = session.getCastDevice().friendlyName;
        element = new CastElement(session, () => { stopCasting(); report(`${name} couldn’t reach Mint. Open Mint at an address the speaker can use too, not localhost.`); });
        const mine = element;
        (session as unknown as { addEventListener(name: string, listener: (event: { volume: number }) => void): void })
          .addEventListener("volumechanged", ({ volume }) => mine.heardVolume(volume));
        set({ speaker: name });
        void player.playOn(element as unknown as HTMLAudioElement).catch(() => {});
      } else if (sessionState === "SESSION_ENDED") {
        element = null; set({ speaker: null });
        // Already back in this tab after "This browser" was chosen; otherwise the speaker was switched off, so stay quiet.
        void player?.playOn(null, true).catch(() => {});
      }
    });
    offer();
  };
  const script = document.createElement("script");
  script.src = SCRIPT; script.async = true;
  script.onerror = () => { loading = false; script.remove(); };
  document.head.append(script);
}

/** Opens the browser's own list of speakers. False when it was closed without a choice. */
export async function chooseSpeaker() {
  if (state.kind === "airplay") { (player?.output as AirPlayElement | undefined)?.webkitShowPlaybackTargetPicker?.(); return false; }
  try { await context?.requestSession(); return true; }
  catch (error) {
    if (error !== "cancel") throw new Error("That speaker didn’t answer. Check that it is on and try again.");
    return false;
  }
}

/** Brings the music back to this tab. */
export function stopCasting() {
  void player?.playOn(null).catch(() => {});
  set({ speaker: null });
  context?.endCurrentSession(true);
}
