// Google Cast speakers and TVs (Android, see plugins/withMintCast.js). The speaker stands in for the phone's audio
// player, so the queue, skips and other devices work as always. It fetches each song itself with a short-lived link.
import { useSyncExternalStore } from "react";
import { Platform } from "react-native";
import { requireOptionalNativeModule } from "expo-modules-core";
import type { AudioPlayer, AudioStatus } from "expo-audio";
import type { Client, Track } from "../../types";

type Event =
  | { kind: "speakers"; speakers: Speaker[] }
  | { kind: "started"; name: string; volume: number }
  | { kind: "ended"; failed: boolean }
  | { kind: "volume"; volume: number }
  | { kind: "press"; command: string }
  | { kind: "status"; token: number; state: "playing" | "paused" | "buffering" | "ended" | "failed" | "taken"; position?: number; duration?: number };
export type Native = {
  addListener(name: "mintCast", listener: (event: Event) => void): { remove(): void };
  mintCastSearch(on: boolean): void; mintCastConnect(id: string): void; mintCastDisconnect(): void; mintCastLoad(song: string): void;
  mintCastPlay(): void; mintCastPause(): void; mintCastSeek(seconds: number): void; mintCastVolume(level: number): void;
};
export type Speaker = { id: string; name: string; tv: boolean };
/** The player that hands its music to the speaker. */
export type CastHost = {
  /** To a speaker with this volume, or back here; `resume` says whether to play on. */
  moved(volume?: number, resume?: boolean): void;
  volume(percent: number): void; press(command: string): void; trouble(text: string): void;
};
/** A song for the speaker; `track` is what its screen shows. */
export type CastSource = { uri: string; type: string; track: Track; art?: string; /** Returns whether it was refused before. */ failed(): boolean };

export function createCast(native: Native | null) {
  let state: { speakers: Speaker[]; speaker?: string } = { speakers: [] };
  let host: CastHost | undefined, playing: ReturnType<typeof castPlayer> | undefined, token = 0, listening = false;
  // Between two speakers, and whether choosing this phone ended the last one.
  let between = false, resume = false, worked = false;
  let connecting: { resolve(): void; reject(error: Error): void } | undefined;
  const listeners = new Set<() => void>();
  const set = (next: Partial<typeof state>) => { state = { ...state, ...next }; listeners.forEach(listener => listener()); };

  const noAnswer = () => new Error("That speaker didn’t answer. Check that it is on and try again.");

  function disconnect(playOn = false) {
    if (!state.speaker && !connecting) return;
    resume = playOn;
    native?.mintCastDisconnect();
  }

  function hear(event: Event) {
    switch (event.kind) {
      case "speakers": return set({ speakers: event.speakers });
      case "started":
        set({ speaker: event.name });
        between = worked = false;
        connecting?.resolve(); connecting = undefined;
        return host?.moved(Math.round(event.volume * 100));
      case "ended": {
        const was = !!state.speaker, on = resume;
        resume = false;
        if (was) set({ speaker: undefined });
        // The old speaker makes way for the chosen one, which carries on.
        if (was && connecting && !event.failed) { between = true; return; }
        connecting?.reject(noAnswer()); connecting = undefined;
        // A speaker that was switched off goes quiet; it doesn't start the phone.
        if (was || between) host?.moved(undefined, on);
        between = false;
        return;
      }
      case "volume": return host?.volume(Math.round(event.volume * 100));
      case "press": return host?.press(event.command);
      case "status": if (playing?.token === event.token) playing.hear(event);
    }
  }

  /** The parts of Expo's player the engine uses. */
  function castPlayer(source: CastSource) {
    const listeners = new Set<(status: AudioStatus) => void>();
    let start = 0, asked = 0, wants = false, sent = false, steady = false, position = 0, duration = (source.track.duration ?? 0) / 1000, level = -1;
    const self = {
      token: ++token,
      hear(event: Extract<Event, { kind: "status" }>) {
        if (event.position !== undefined && event.state !== "ended") position = event.position;
        if (event.duration) duration = event.duration;
        const { state } = event;
        if (state === "playing") worked = true;
        if (state === "failed" && source.failed() && !worked) {
          host?.trouble("That speaker couldn’t reach Mint, so the music is back on this phone.");
          return disconnect(true);
        }
        if (state === "taken") { sent = false; start = position; wants = false; }
        // Pause pressed while it loaded; afterwards the speaker's own buttons count.
        if (!steady && (state === "playing" || state === "paused")) {
          steady = true;
          if (start !== asked) native!.mintCastSeek(start);
          if ((state === "playing") !== wants) return void (wants ? native!.mintCastPlay() : native!.mintCastPause());
        }
        if (state === "playing" || state === "paused") wants = state === "playing";
        const status = { isLoaded: true, isBuffering: state === "buffering", currentTime: position, duration, playing: state === "playing",
          didJustFinish: state === "ended", playbackState: state === "failed" ? "failed" : "ready" } as unknown as AudioStatus;
        for (const listener of [...listeners]) listener(status);
      },
      player: {
        isLoaded: true, shouldCorrectPitch: true,
        get paused() { return !wants; }, get duration() { return duration; },
        get volume() { return level; },
        set volume(next: number) { if (next === level) return; const first = level < 0; level = next; if (!first && playing === self) native!.mintCastVolume(next); },
        play() {
          wants = true;
          if (sent) return steady ? native!.mintCastPlay() : undefined;
          sent = true; steady = false; asked = start;
          native!.mintCastLoad(JSON.stringify({ token: self.token, url: source.uri, type: source.type, title: source.track.title, artist: source.track.artist,
            album: source.track.album ?? "", art: source.art ?? "", position: start, play: true }));
        },
        pause() { wants = false; if (sent && steady && playing === self) native!.mintCastPause(); },
        async seekTo(seconds: number) { start = position = seconds; if (sent && steady) native!.mintCastSeek(seconds); },
        addListener(name: string, listener: (status: AudioStatus) => void) {
          if (name !== "playbackStatusUpdate") return { remove() {} };
          listeners.add(listener);
          return { remove() { listeners.delete(listener); } };
        },
        setPlaybackRate() {}, setActiveForLockScreen() {}, clearLockScreenControls() {}, release() { listeners.clear(); },
      } as unknown as AudioPlayer,
    };
    return self;
  }

  return {
    get state() { return state; },
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    /** Looks for speakers while the Devices list is open. */
    search(on: boolean) {
      if (!native?.mintCastSearch) return;
      if (!listening) { listening = true; native.addListener("mintCast", hear); }
      native.mintCastSearch(on);
    },
    connect(id: string) {
      return new Promise<void>((resolve, reject) => {
        connecting?.reject(new Error("Another speaker was chosen."));
        const mine = connecting = { resolve, reject };
        native!.mintCastConnect(id);
        setTimeout(() => { if (connecting === mine) { native!.mintCastDisconnect(); hear({ kind: "ended", failed: true }); reject(noAnswer()); } }, 30000);
      });
    },
    /** `playOn`: the music carries on here. */
    disconnect,
    attach(next: CastHost) { host = next; return () => { if (host === next) host = undefined; }; },
    create(source: CastSource) { playing = castPlayer(source); return playing.player; },
  };
}

export const cast = createCast(Platform.OS === "android" ? requireOptionalNativeModule<Native>("ExpoAudio") : null);
export const useCast = () => useSyncExternalStore(cast.subscribe, () => cast.state, () => cast.state);

/** Links for one sign-in's songs. A song the speaker refused is asked for as MP3 the next time. */
export function castLinks(client: Client) {
  const refused = new Set<string>();
  return async (track: Track): Promise<CastSource> => {
    const { path, type } = await client.request<{ path: string; type: string }>(`/api/player/cast/${encodeURIComponent(track.id)}`, "POST", {});
    const mp3 = refused.has(track.id);
    return { uri: `${client.server}${path}${mp3 ? "?format=mp3" : ""}`, type: mp3 ? "audio/mpeg" : type, track,
      art: track.thumb ? client.url(track.thumb) : undefined, failed() { const again = refused.has(track.id); refused.add(track.id); return again; } };
  };
}
