import assert from "node:assert/strict";
import test from "node:test";
import type { TrackView } from "@mint/core/events";
import { isEnhanced, mixEntries, mixTarget } from "./playlist-mix";

const track = (id: string) => ({ id, title: id } as TrackView);

test("one suggestion follows every second song and leftovers trail the playlist", () => {
  const songs = ["a", "b", "c"].map((id) => ({ key: id, track: track(id) }));
  const merged = mixEntries(songs, ["x", "y"].map((id) => ({ track: track(id), reason: "r" })));
  assert.deepEqual(merged.map((row) => row.key), ["a", "b", "enhanced:x", "c", "enhanced:y"]);
  assert.deepEqual(merged.map((row) => isEnhanced(row.key)), [false, false, true, false, true]);
});

test("suggestion count scales with playlist size within bounds", () => {
  assert.equal(mixTarget(1), 3);
  assert.equal(mixTarget(20), 10);
  assert.equal(mixTarget(500), 30);
});
