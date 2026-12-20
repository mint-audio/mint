import assert from "node:assert/strict";
import test from "node:test";
import { creature } from "../src/creature.ts";
import { readCompanion } from "../src/feature-ui.ts";

const pet = readCompanion({ name: "Pip", frames: ["a", "b"], dance: ["c", "d"], happy: ["e"], held: ["f"], pace: 600, beat: 480, acts: [{ frames: ["w", "x"], step: 2, pace: 200 }, { frames: ["y"] }, { frames: [] }] })!;
const calm = { playing: false, happy: false, held: false };

test("a creature rests, dances to the beat and is happy or held before anything else", () => {
  const next = creature(() => 0.99);
  assert.deepEqual(["a", "b", "a"], [0, 0, 0].map(() => next(pet, calm).frame));
  assert.deepEqual(next(pet, { ...calm, playing: true }), { frame: "c", ms: 480, at: 0 });
  assert.deepEqual(next(pet, { ...calm, playing: true, happy: true }), { frame: "e", ms: 420, at: 0 });
  assert.equal(next(pet, { playing: true, happy: true, held: true }).frame, "f");
  // An older plugin knows nothing of this.
  const old = creature(() => 0)(readCompanion({ name: "Pip", frames: ["a"] })!, { ...calm, playing: true, held: true });
  assert.deepEqual(old, { frame: "a", ms: 220, at: 0 });
});

test("now and then it does something, never twice the same, and stays on its leash", () => {
  const next = creature(() => 0), seen: string[] = [], places: number[] = [];
  for (let i = 0; i < 60; i++) { const { frame, at } = next(pet, calm, [-5, 1]); seen.push(frame); places.push(at); }
  assert.match(seen.join(""), /^abwx/);
  assert.doesNotMatch(seen.join(""), /yy/);
  assert.ok(places.every((at) => at >= -5 && at <= 1) && new Set(places).size > 2, places.join());
  // Without room it doesn't walk, and it stays where it is put.
  const tied = creature(() => 0);
  for (let i = 0; i < 30; i++) assert.equal(tied(pet, calm).at, 0);
  assert.equal(next(pet, { ...calm, held: true }, [-5, 1]).at, 0);
});
