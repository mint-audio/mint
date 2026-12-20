import { expectedPositionMs, finishedNaturally } from "../../../../web/src/browser/jam-state.ts";
import type { Entry, Jam } from "./jam";

/** This phone's player. `queued` holds the Jam entries it has, starting with the one it is on; positions are in seconds. */
export type Local = {
  entryId?: number; queued: (number | undefined)[]; position: number; duration: number;
  playing: boolean; loading: boolean; failed: boolean; slept?: boolean;
};

/** What the player must do now. Nothing set means it is following the Jam already. */
export type Step = {
  load?: { position: number; playing: boolean };
  /** The songs after this one changed. */
  tail?: boolean;
  seek?: number; toggle?: boolean;
  /** Tell the Jam that this entry is over. */
  ended?: number;
};

// Enough to keep going for an hour or more without hearing from the server.
const AHEAD = 25;
const DRIFT = 0.65, SETTLE_MS = 2500, REPORT_MS = 5000, ABANDONED_MS = 10000;

/** The Jam's current song and the ones after it, loaded together so the phone moves on by itself. */
export function songsAhead(jam: Pick<Jam, "queue" | "playback">): Entry[] {
  const at = jam.queue.findIndex(e => e.entryId === jam.playback.entryId);
  return at < 0 ? [] : jam.queue.slice(at, at + AHEAD);
}

/** Keeps one player in step with a Jam. It only looks at the clock it is given, so anything may drive it. */
export function jamFollower() {
  let joined: string | undefined, stamp = "", settled = 0, held = false, again = false;
  let last: Local | undefined;
  let report: { entryId: number; until: number } | undefined;
  function over(entryId: number, now: number): Step {
    if (report?.entryId === entryId && now < report.until) return {};
    report = { entryId, until: now + REPORT_MS };
    return { ended: entryId };
  }
  return {
    /** Paused on this phone only (lock screen, headphones, sleep timer) while the Jam plays on. */
    get held() { return held; },
    rejoin() { held = false; settled = 0; again = true; },
    /** Tries a song that broke off once more, unless it was paused here. */
    retry() { settled = 0; again = true; },
    /** For a phone that stays quiet: whoever plays the song says when it is over, unless nobody is left to. */
    watch({ queue, playback }: Pick<Jam, "queue" | "playback">, now: number, serverNow: number): Step {
      const duration = queue.find(e => e.entryId === playback.entryId)?.durationSec;
      return playback.entryId !== null && playback.playing && duration && expectedPositionMs(playback, serverNow) > duration * 1000 + ABANDONED_MS
        ? over(playback.entryId, now) : {};
    },
    step(jam: Jam, local: Local, now: number, serverNow: number): Step {
      const { playback } = jam, ahead = songsAhead(jam), entry = ahead[0];
      const before = last;
      last = local;
      if (!entry) return local.playing ? { toggle: true } : {};
      const key = [jam.id, entry.entryId, playback.playing, playback.positionMs, playback.updatedAtMs].join();
      const changed = key !== stamp;
      stamp = key;
      const target = expectedPositionMs(playback, serverNow) / 1000;
      const here = joined === jam.id && local.entryId === entry.entryId;
      const duration = (here && local.duration) || entry.durationSec || 0;
      const ended = () => over(entry.entryId, now);
      const natural = !!before?.playing && finishedNaturally({ time: before.position * 1000, duration: before.duration * 1000 });
      const finished = natural && before.entryId === entry.entryId;
      // The player goes back to the start after its last song. Any other stop was asked for on this phone, also between two songs.
      const stopped = natural && before.entryId === local.entryId && !local.playing && local.position < 1;
      if (local.playing) held = again = false;
      else if (local.slept && !again) held = true;
      else if (joined === jam.id && playback.playing && before?.playing && !local.failed && !stopped) held = true;
      // The Jam hasn't heard yet that this song is over.
      if (joined === jam.id && playback.playing && !changed && report?.entryId === entry.entryId && now < report.until) return {};

      if (!here) {
        if (joined === jam.id) {
          const beyond = ahead.some(e => e.entryId === local.entryId);
          if (playback.playing && beyond && (finished || (duration > 0 && target >= duration))) return ended();
          // Someone else finished first; this phone is about to move on by itself.
          if (local.playing && local.queued[1] === entry.entryId && local.duration > 0 && local.duration - local.position < 1.5) return {};
        }
        joined = jam.id;
        settled = now + SETTLE_MS;
        return { load: { position: target, playing: playback.playing && !held } };
      }

      const tail = ahead.length !== local.queued.length || ahead.some((e, i) => e.entryId !== local.queued[i]);
      const step: Step = tail ? { tail } : {};
      if (!playback.playing) {
        if (local.playing) step.toggle = true;
      } else {
        if (stopped) return ended();
        if (duration > 0 && target >= duration + 1) return { ...step, ...ended() };
        if (!local.playing && !held && (!local.failed || again || changed) && !local.loading && (changed || now >= settled)) {
          step.toggle = true;
          again = false;
        }
      }
      const together = local.playing === playback.playing || step.toggle;
      if (together && !local.loading && (changed || now >= settled) && Math.abs(local.position - target) > DRIFT &&
          !(duration > 0 && target >= duration)) {
        step.seek = target;
        settled = now + SETTLE_MS;
      }
      return step;
    },
  };
}
