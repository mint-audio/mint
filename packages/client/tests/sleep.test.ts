import assert from "node:assert/strict";
import test from "node:test";
import { END_OF_SONG, sleepLabel, sleepLeft, sleepTime, sleepVolume } from "../src/sleep";

test("a sleep timer keeps the volume, then fades over the last seconds", () => {
  const at = sleepTime(15, 1000);
  assert.equal(at, 901_000);
  assert.equal(sleepLabel(at, 1000), "15 min left");
  assert.equal(sleepLabel(at, 900_900), "1 min left");
  assert.equal(sleepVolume(at, 1000), 1);
  assert.equal(sleepVolume(at, 896_000), .5);
  assert.equal(sleepVolume(at, 999_000), 0);
});

test("no timer and the end of a song never fade or run out", () => {
  for (const at of [null, undefined, sleepTime(0), sleepTime(END_OF_SONG)]) {
    assert.equal(sleepLeft(at), Infinity);
    assert.equal(sleepVolume(at), 1);
  }
  assert.equal(sleepLabel(null), "Off");
  assert.equal(sleepLabel(END_OF_SONG), "End of this song");
});
