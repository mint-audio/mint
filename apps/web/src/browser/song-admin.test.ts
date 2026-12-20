import assert from "node:assert/strict";
import test from "node:test";
import { missedBy } from "./song-admin";

test("removing says who would miss a song", () => {
  const usage = { songs: 1, bytes: 1, kept: 0, likes: 0, playlists: 0, listeners: 0 };
  assert.equal(missedBy(usage), "Nobody has played, liked or saved it.");
  assert.equal(missedBy({ ...usage, listeners: 3, likes: 1 }), "3 people played and 1 person liked it.");
  assert.equal(missedBy({ ...usage, playlists: 2 }), "It’s in 2 playlists.");
  assert.equal(missedBy({ ...usage, songs: 9, likes: 2, playlists: 1 }), "2 people liked them, and they’re in 1 playlist.");
});
