import assert from "node:assert/strict";
import { test } from "node:test";
import { CHORUS_COLOR, followBeats, nextStart, songShape } from "../src/song-shape";

const part = (label: string, startSec: number, endSec: number) => ({ label, startSec, endSec, energy: 0.5, loudnessDb: -9 });
const beats = Array.from({ length: 120 }, (_, i) => i / 2);
const analysis = {
  version: 3, durationSec: 100, hook: { startSec: 20, endSec: 50, confidence: 0.9 },
  sections: [part("A", 0, 20), part("B", 20, 40), part("A", 40, 60), part("B", 60, 80), part("B", 80, 90), part("C", 90, 100)],
  rhythm: { beats, downbeats: beats.filter((_, i) => i % 4 === 0), beatsPerBar: 4, confidence: 0.8 },
};

test("a song's parts are coloured alike and its choruses can be jumped to in turn", () => {
  const shape = songShape(analysis)!;
  assert.equal(shape.bands.length, 6);
  assert.equal(shape.bands[0]!.color, shape.bands[2]!.color);
  assert.deepEqual(shape.bands.map(band => band.color === CHORUS_COLOR), [false, true, false, true, true, false]);
  assert.deepEqual(shape.jump, { label: "Chorus", starts: [20, 60] });
  assert.equal(nextStart(shape.jump!.starts, 0), 20);
  assert.equal(nextStart(shape.jump!.starts, 20.2), 60);
  assert.equal(nextStart(shape.jump!.starts, 95), 20);
  assert.equal(shape.beats.filter(beat => beat.strong).length, 30);
});

test("what Mint isn't sure of, or never measured, is left out", () => {
  assert.equal(songShape(null), null);
  assert.equal(songShape({ durationSec: 0 }), null);
  assert.deepEqual(songShape({ version: 1, durationSec: 100 }), { bands: [], beats: [], jump: null });
  const unsure = songShape({ ...analysis, hook: { ...analysis.hook, confidence: 0.4 }, rhythm: { ...analysis.rhythm, confidence: 0.3 } })!;
  assert.deepEqual([unsure.jump, unsure.beats, unsure.bands.length], [{ label: "Best bit", starts: [20] }, [], 6]);
  assert.equal(songShape({ ...analysis, hook: { ...analysis.hook, startSec: 0, confidence: 0.4 } })!.jump, null);
  assert.deepEqual(songShape({ ...analysis, sections: [part("A", 0, 100)], hook: { startSec: 0, endSec: 30, confidence: 1 } })!.bands, []);
  const fast = { ...analysis, rhythm: { ...analysis.rhythm, beats: beats.map(at => at / 2), downbeats: beats.filter((_, i) => i % 4 === 0).map(at => at / 2) } };
  assert.ok(songShape(fast)!.beats.every(beat => beat.strong));
});

test("the pulse counts on between reports, once for each beat, and stops when the song does", t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: 0 });
  const hits: [number, boolean][] = [];
  const follow = followBeats(songShape(analysis)!.beats, strong => hits.push([Date.now(), strong]));
  const pass = (ms: number) => { for (let i = 0; i < ms; i += 10) t.mock.timers.tick(10); };
  follow.at(0.3, true);
  pass(800);
  assert.deepEqual(hits, [[200, false], [700, false]]);
  // A report that lags behind the beat that just sounded.
  follow.at(0.95, true);
  pass(540);
  assert.deepEqual(hits.slice(2), []);
  pass(20);
  assert.deepEqual(hits.slice(2), [[1350, false]]);
  follow.at(1.6, true, 2);
  pass(210);
  assert.deepEqual(hits.slice(3), [[1560, true]]);
  follow.at(2, false);
  pass(3000);
  assert.equal(hits.length, 4);
  // No report for a while: the player may be buffering.
  follow.at(10.1, true);
  pass(10_000);
  assert.equal(hits.length, 9);
  follow.stop();
});
