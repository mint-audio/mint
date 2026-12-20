// The plugin that hosts the music, on the phone. It outlives its card: the player's reports drive it, so a new set is
// lined up before the last one ends, also behind the lock screen, where Android holds timers back. What happens between
// two songs is in packages/client/src/host.ts, for every app; what to play and say is the plugin's.
import { useEffect, useSyncExternalStore } from "react";
import { currentHost, featureHostPath, featureCallPath, onFeatures, type FeatureHost } from "@mint/client/features";
import { createHost, type Host, type HostView } from "@mint/client/host";
import type { Client, Track } from "../../types";
import type { NativePlayer } from "../player/engine";
import { remote } from "../player/remote";

type Listening = { player: NativePlayer; offline: boolean; downloads: Track[]; liked: Set<string> };
export type HostSession = Host<Track> & { /** What the top of the app sees. */ listen(now: Listening): void };

/** The names under which the phone kept these while the DJ was a part of Mint. */
const BEFORE: Record<string, string> = { who: "djPersona", line: "djLine" };
const whole = (song: Track): Track => ({ ...song, artist: song.artist ?? "" });

export function hostSession(client: Client, { feature, name }: Pick<FeatureHost, "feature" | "name">): HostSession {
  let player: NativePlayer | undefined;
  const at = (key: string) => `host:${feature}:${key}`, old = feature === "dj";
  const host = createHost<Track>({
    name, oneInJam: true,
    ask: body => client.request(featureHostPath(feature), "POST", body),
    read: <T,>(key: string) => client.read<T>(at(key)) ?? (old && BEFORE[key] ? client.read<T>(BEFORE[key]) : undefined),
    write: (key, value) => client.write(at(key), value),
    before: () => old ? client.read("djMemory") : undefined,
    play: songs => player!.play(songs.map(whole)),
    enqueue: songs => songs.forEach(song => player!.enqueue(whole(song))),
    speak: ({ text, sound }, { voice }) => player!.announce(text, { language: voice.language, rate: voice.rate, pitch: voice.pitch, sound: sound && featureCallPath(feature, sound) }),
    prepare: ({ sound }) => { if (sound) client.prepareSpeech(featureCallPath(feature, sound)); },
    hold: on => player?.holdAutoplay?.(on, "host"),
  });
  return { ...host, listen({ player: now, offline, downloads, liked }) {
    player = now;
    host.observe({
      current: now.current, coming: now.queue.slice(now.index + 1), index: now.index, time: now.position * 1000, duration: now.duration * 1000,
      playing: now.playing || now.loading, failed: !!now.failed, slept: !!now.slept, offline, downloads, liked, jam: remote.inJam, spoken: now.spoken,
    });
  } };
}

const sessions = new WeakMap<Client, HostSession & { of: string }>();
/** The session of whoever hosts the music here; nothing where no plugin does. */
export function hostFor(client: Client): HostSession | undefined {
  const here = currentHost(), known = sessions.get(client), of = here ? `${here.feature} ${here.name}` : "";
  if (known?.of === of) return known;
  if (!here) { sessions.delete(client); return undefined; }
  const next = { ...hostSession(client, here), of };
  sessions.set(client, next);
  return next;
}

const NOBODY: HostView = { active: false, busy: false, line: "", said: 0, message: "", set: "", person: undefined, people: [], chips: [] };
const nothing = () => () => {}, nobody = () => NOBODY;
/** What Mint calls it, and its colours. */
export const useHosted = () => useSyncExternalStore(onFeatures, currentHost, currentHost);
export function useHost(client: Client) {
  const about = useHosted(), host = about ? hostFor(client) : undefined;
  return { about, host, ...useSyncExternalStore(host?.subscribe ?? nothing, host?.snapshot ?? nobody, nobody) };
}

/** Keeps it going from the top of the app, whatever page is open. */
export function useHostSession(client: Client, { player, offline, downloads, liked }: Omit<Listening, "player"> & { player: unknown }) {
  useHosted();
  const host = hostFor(client);
  useEffect(() => { host?.listen({ player: player as NativePlayer, offline, downloads, liked }); });
  useEffect(() => () => host?.end(), [host]);
}
