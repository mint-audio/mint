import { createAlong } from "@mint/client/along";
import { memberPlaying } from "@mint/client/people";
import { jamBridge } from "./jam-bridge";
import type { NativePlayer } from "./native-player";
import { getLocalDeviceId } from "./device-client";
import { serverClock } from "./playback-sync";
import type { PlayerCommand, PlayerItem } from "./player-protocol";

/** This browser playing the same as another device, when asked to from the Devices list. */
export const playAlong = createAlong({
  ask: async () => {
    const response = await fetch("/api/devices/clock", { cache: "no-store" });
    if (!response.ok) throw new Error("This server has no clock to share.");
    return (await response.json() as { now: number }).now;
  },
  rough: () => serverClock.now(),
  member: (id) => memberPlaying(async (path) => {
    const response = await fetch(path, { cache: "no-store", signal: AbortSignal.timeout(10_000) });
    if (!response.ok) throw new Error("Couldn’t hear what they play.");
    return response.json();
  }, id),
});

export function stopPlayingAlong(player: NativePlayer) {
  playAlong.leave();
  player.follow(null);
}

let followed: NativePlayer | null = null;
/** Stops listening with a member, from outside the player. */
export function stopListeningWith() {
  if (!playAlong.person || !followed) return;
  stopPlayingAlong(followed);
  followed.pause();
}

/** These keep the song, so they don't end listening along with another member. */
const SAME_SONG = new Set<PlayerCommand["action"]>(["pause", "resume", "toggle", "volume", "speed", "dsp", "format", "sing", "sleep", "state"]);
/** Whether this choice of the listener ends playing along. With a device of theirs, that device has the other controls. */
export const endsAlong = ({ action }: PlayerCommand) => playAlong.on &&
  (playAlong.person ? !SAME_SONG.has(action) : ["play", "collection", "items", "context", "back"].includes(action));

/** Keeps the player in step while it plays along. */
export function followAlong(player: NativePlayer, songs: (ids: string[]) => Promise<PlayerItem[]>, quiet: (error: unknown) => void) {
  let turn = 0, joined = false;
  followed = player;
  const run = async (work: (current: () => boolean) => Promise<void>) => {
    const mine = ++turn;
    try { await work(() => mine === turn && playAlong.on); } catch (error) { quiet(error); }
  };
  const timer = setInterval(() => {
    if (!playAlong.on) { joined = false; return; }
    // A Jam has its own songs.
    if (jamBridge.active()) return stopPlayingAlong(player);
    // After a sleep timer only the listener starts the music again, as they do by joining.
    if (player.getState().slept) {
      if (joined) return stopPlayingAlong(player);
      player.sleepUntil(null);
    }
    joined = true;
    const step = playAlong.step(getLocalDeviceId(), player.alongState());
    if (step.leave) {
      const { person } = playAlong;
      stopPlayingAlong(player);
      // When a friend is gone, their song may play to its end here.
      if (!person) player.pause();
      return;
    }
    const { load, next } = step;
    if (load) {
      const asked = Date.now();
      void run(async (current) => {
        const tracks = await songs(load.ids);
        // Finding the songs took time too.
        if (current()) await player.follow(tracks, { playing: load.playing, position: (load.position * 1000) + (load.playing ? Date.now() - asked : 0) });
      });
      return;
    }
    if (next !== undefined) void run(async (current) => {
      const tracks = next ? await songs([next]) : [];
      if (current()) await player.follow(tracks);
    });
    if (step.speed !== undefined) player.setSpeed(step.speed);
    if (step.seek !== undefined) void player.execute({ action: "seek", value: step.seek * 1000 }).catch(quiet);
    if (step.toggle) void player.execute({ action: player.getState().playing ? "pause" : "resume" }).catch(quiet);
  }, 250);
  return () => { clearInterval(timer); playAlong.leave(); if (followed === player) followed = null; };
}
