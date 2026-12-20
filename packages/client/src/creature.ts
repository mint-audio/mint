/** How the small creature of a plugin moves, the same in every app: it rests, and now and then does something by itself. */
import type { Companion } from "./feature-ui";

/** One thing it does: pictures shown once, one after the other. With `step` it walks that many letters for each. */
export type CreatureAct = { frames: string[]; pace?: number; step?: number };
export type CreatureMood = { playing: boolean; happy: boolean; held: boolean };
/** How far it may stray from where somebody put it, in letters: to the left (below 0) and to the right. */
export type Leash = readonly [left: number, right: number];
export type CreatureNext = { frame: string; /** Until the next one, in milliseconds. */ ms: number; /** Where it stands now, in letters from its place. */ at: number };

/** It does something by itself about this often, counted in pictures of rest. */
const OFTEN = 0.14;

export function creature(random: () => number = Math.random) {
  let turn = 0, at = 0, last = -1, doing: { act: CreatureAct; frame: number; way: number } | null = null, was = "";
  return (pet: Companion, { playing, happy, held }: CreatureMood, [left, right]: Leash = [0, 0]): CreatureNext => {
    const mood = held ? "held" : happy && pet.happy ? "happy" : playing && pet.dance ? "dance" : "rest";
    if (mood !== was) { turn = 0; was = mood; if (mood !== "rest") doing = null; }
    // Somebody who takes it puts it down where they want it.
    if (held) at = 0;
    at = Math.max(left, Math.min(right, at));
    const show = (frames: string[], ms: number) => ({ frame: frames[turn++ % frames.length]!, ms, at });
    if (mood === "held") return show(pet.held ?? pet.happy ?? pet.frames, 220);
    if (mood === "happy") return show(pet.happy!, Math.min(pet.pace, 420));
    if (mood === "dance") return show(pet.dance!, pet.beat ?? pet.pace);
    const acts = pet.acts ?? [];
    if (!doing && acts.length && turn > 1 && random() < OFTEN) {
      // Not the same one twice in a row, and no walk without room for it.
      const can = acts.map((act, index) => ({ act, index })).filter(({ act, index }) => (acts.length < 2 || index !== last) && (!act.step || right - left >= 3));
      const chosen = can[Math.floor(random() * can.length)];
      if (chosen) {
        const { step = 0, frames } = chosen.act, far = step * frames.length;
        // Towards the side with more room, unless both have enough.
        const way = at + far > right ? -1 : at - far < left ? 1 : random() < 0.5 ? -1 : 1;
        last = chosen.index; doing = { act: chosen.act, frame: 0, way };
      }
    }
    if (!doing) return show(pet.frames, pet.pace);
    const { act, frame, way } = doing;
    at = Math.max(left, Math.min(right, at + way * (act.step ?? 0)));
    if (++doing.frame >= act.frames.length) doing = null;
    return { frame: act.frames[frame]!, ms: act.pace ?? pet.pace, at };
  };
}
