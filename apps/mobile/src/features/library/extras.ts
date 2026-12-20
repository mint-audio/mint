// What a downloaded song needs besides its audio to feel normal offline: its cover, lyrics and volume level.
// The answers stay in the client's cache, where the player already looks when there is no connection.
import type { Track } from "../../types";
import { HttpError, unreachable } from "../../services/transport.ts";

type Deps = {
  read<T>(key: string): T | undefined;
  write(key: string, value: unknown): void;
  request<T>(path: string): Promise<T>;
  tracks(): Track[];
  /** Covers of downloaded lists. */
  covers(): (string | undefined)[];
  /** Saves a cover; false when it couldn't. */
  cover(path?: string): Promise<boolean>;
  offline(): boolean;
  /** False while downloads wait for Wi-Fi. */
  ready(): boolean;
  now?(): number;
  pause?(): Promise<void>;
};

const hour = 3600000;

export function downloadExtras(deps: Deps) {
  const now = deps.now ?? Date.now;
  // Mint answers 30 lyrics requests a minute; this leaves room for the song on screen.
  const pause = deps.pause ?? (() => new Promise<void>(resolve => setTimeout(resolve, 4000)));
  const first = new Set<string>(), later = new Map<string, number>();
  let running = false, stopped = false;
  /** Per song: 0 once it has everything, otherwise when Mint was last asked. New songs get their level later. */
  const asked = () => deps.read<Record<string, number>>("downloadExtras") ?? {};

  function next() {
    const tracks = deps.tracks(), known = asked();
    return tracks.find(track => first.has(track.id)) ?? (!deps.ready() ? undefined : tracks.find(({ id }) =>
      known[id] !== 0 && now() - (known[id] ?? -Infinity) >= 24 * hour && now() - (later.get(id) ?? -Infinity) >= hour));
  }
  async function complete({ id, thumb }: Track) {
    const lyrics = `/api/player/lyrics/${encodeURIComponent(id)}`, level = `/api/player/analysis/${encodeURIComponent(id)}`;
    let whole = await deps.cover(thumb);
    try { if (deps.read(`get:${lyrics}`) === undefined) await deps.request(lyrics); }
    catch (error) { if (busy(error)) throw error; whole = false; }
    const has = deps.read<{ result: unknown }>(`get:${level}`)?.result;
    try { if (!has && !(await deps.request<{ result: unknown }>(level)).result) whole = false; }
    catch (error) { if (busy(error)) throw error; whole = false; }
    return whole;
  }
  const busy = (error: unknown) => unreachable(error) || (error as HttpError).status === 429;
  async function run() {
    for (const path of deps.ready() ? deps.covers() : []) {
      if (path && now() - (later.get(path) ?? -Infinity) >= hour && !await deps.cover(path)) later.set(path, now());
    }
    for (let track = next(); track && !stopped && !deps.offline(); track = next()) {
      first.delete(track.id);
      try {
        const whole = await complete(track);
        if (stopped) return;
        const known = { ...asked(), [track.id]: whole ? 0 : now() };
        deps.write("downloadExtras", Object.fromEntries(deps.tracks().flatMap(({ id }) => id in known ? [[id, known[id]]] : [])));
      } catch { later.set(track.id, now()); }
      await pause();
    }
  }
  function wake() {
    if (running || stopped || deps.offline()) return;
    running = true;
    void run().finally(() => { running = false; });
  }
  return {
    wake,
    /** A song the listener just saved by hand goes first, also on mobile data. */
    add(track: Track) { first.add(track.id); wake(); },
    stop() { stopped = true; },
  };
}
