// "Play here too": this phone plays the same as another of your devices, or as a member who shares what they play. The steering is shared with the browser;
// this feeds it the phone's player.
import { useEffect, useRef } from "react";
import { AppState } from "react-native";
import { createAlong } from "../../../../../packages/client/src/along";
import { memberPlaying } from "@mint/client/people";
import { serverClock } from "../../../../web/src/lib/playback-sync";
import type { Client, Track } from "../../types";
import type { NativePlayer } from "../player/engine";
import { remote } from "../player/remote";

type Along = ReturnType<typeof createAlong>;
const made = new WeakMap<Client, Along>();

export function alongFor(client: Client): Along {
  let along = made.get(client);
  if (!along) made.set(client, along = createAlong({
    ask: async () => (await client.request<{ now: number }>("/api/devices/clock")).now, rough: () => serverClock.now(),
    member: id => memberPlaying(path => client.request(path), id),
  }));
  return along;
}

/** Seconds into the song right now; the player itself only says so twice a second. */
export const heardAt = (p: NativePlayer) => p.position + (p.playing && p.at ? Math.max(0, Math.min(1500, Date.now() - p.at)) / 1000 : 0);

/** Ends playing along and goes quiet, unless a Jam has the player now. A friend's song may play on. */
export function leaveAlong(client: Client, player: NativePlayer) {
  const along = alongFor(client), { person } = along;
  along.leave();
  if (remote.inJam) return;
  player.follow(null);
  if (!person && player.playing) player.toggle();
}

/** The player while it plays along with a member: anything but pausing ends that, and then does what was asked. */
export function besideMember(client: Client, player: NativePlayer): NativePlayer {
  const own = { ...player };
  for (const name of ["play", "select", "next", "previous", "seek", "enqueue", "remove", "move", "mix", "goBack"] as const) {
    const act = player[name] as ((...args: unknown[]) => unknown) | undefined;
    if (!act) continue;
    (own as Record<string, unknown>)[name] = (...args: unknown[]) => {
      if (alongFor(client).person) leaveAlong(client, player);
      return act(...args);
    };
  }
  return own;
}

/** `refresh` asks for the list of devices: behind the lock screen the live events may have stopped. */
export function usePlayAlong(client: Client, player: NativePlayer, here: string | null, offline: boolean, refresh: () => Promise<void>) {
  const along = alongFor(client);
  const latest = useRef({ player, here, refresh });
  latest.current = { player, here, refresh };
  const turn = useRef(0), asked = useRef(0), joined = useRef(false);
  const tick = useRef(() => {});
  tick.current = () => {
    const { player: p } = latest.current;
    if (!along.on) {
      joined.current = false;
      // The others keep time with normal speed only.
      if (p.playing && p.speed !== 1 && along.joined(here)) p.configure({ speed: 1 });
      // Behind the lock screen no live event says that another device has joined.
      if (p.playing && !offline && AppState.currentState !== "active" && Date.now() - asked.current > 60000) {
        asked.current = Date.now();
        void refresh().catch(() => {});
      }
      return;
    }
    // After a sleep timer only the listener starts the music again, as they do by joining.
    if (remote.inJam || p.slept && joined.current) return leaveAlong(client, p);
    joined.current = true;
    if (p.slept) return p.sleepUntil(null);
    // It plays on through a short gap, such as Wi-Fi to mobile data.
    if (offline) return;
    if (along.quiet && Date.now() - asked.current > 8000) {
      asked.current = Date.now();
      void refresh().catch(() => {});
    }
    const step = along.step(here, { trackId: p.current?.id ?? null, nextId: p.queue[p.index + 1]?.id ?? null, position: heardAt(p),
      duration: p.duration, playing: p.playing, loading: p.loading || p.playing && !p.at });
    if (step.leave) return leaveAlong(client, p);
    const songs = async (ids: string[], use: (tracks: Track[]) => void) => {
      const mine = ++turn.current;
      try {
        const { items } = ids.length ? await client.request<{ items: Track[] }>("/api/player/items", "POST", { ids }) : { items: [] };
        if (mine === turn.current && along.on) use(items);
      } catch { /* It asks again. */ }
    };
    const { load, next } = step;
    if (load) {
      const from = Date.now();
      return void songs(load.ids, tracks => latest.current.player.follow(tracks,
        { playing: load.playing, position: load.position + (load.playing ? (Date.now() - from) / 1000 : 0) }, !along.device));
    }
    if (next !== undefined) void songs(next ? [next] : [], tracks => {
      const { current } = latest.current.player;
      if (current && current.id === p.current?.id) latest.current.player.follow([current, ...tracks], undefined, !along.device);
    });
    if (step.speed !== undefined) p.bend(step.speed);
    if (step.seek !== undefined) p.seek(step.seek);
    if (step.toggle) p.toggle();
  };
  // Every report from the player renders this, also behind the lock screen; the timer covers a silent player.
  useEffect(() => { tick.current(); });
  useEffect(() => {
    const timer = setInterval(() => tick.current(), 500);
    const opened = AppState.addEventListener("change", () => tick.current());
    return () => { clearInterval(timer); opened.remove(); };
  }, [client]);
  useEffect(() => () => { if (along.on) leaveAlong(client, latest.current.player); }, [client]);
}
