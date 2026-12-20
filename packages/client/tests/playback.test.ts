import assert from "node:assert/strict";
import test from "node:test";
import { playerItemSchema, trackPlayerItem } from "../src/playback.ts";

test("a song keeps its explicit mark on its way to the player, and older servers may leave it out", () => {
  const song = { id: "a", title: "Song", artist: "Band", album: null, artworkUrl: "" };
  assert.equal(playerItemSchema.parse(trackPlayerItem({ ...song, explicit: true })).explicit, true);
  assert.equal(playerItemSchema.parse(trackPlayerItem(song)).explicit, undefined);
});
