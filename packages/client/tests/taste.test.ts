import assert from "node:assert/strict";
import { test } from "node:test";
import { allBlocked, artistKey, blocked } from "../src/taste";

test("a block covers one song, or every song the artist leads", () => {
  const blocks = { exclusions: ["s1"], excludedArtists: ["night ferry", "tyler, the creator"] };
  assert.equal(blocked(blocks, { id: "s1", artist: "Other" }), true);
  assert.equal(blocked(blocks, { id: "s2", artist: "Other" }), false);
  assert.equal(blocked(blocks, { id: "s2", artist: "Night Ferry, Guest" }), true);
  assert.equal(blocked(blocks, { id: "s2", artist: "Guest, Night Ferry" }), false);
  assert.equal(blocked(blocks, { artist: "Tyler, The Creator" }), true);
  assert.equal(blocked({}, { id: "s1", artist: "Night Ferry" }), false);
  assert.equal(blocked({ excludedArtists: ["beyoncÉ"] }, { artist: "BEYONCÉ" }), true);
  assert.equal(artistKey("Crosby, Stills, Nash & Young"), "crosby, stills, nash & young");
});

test("a playlist is kept out once all its songs are", () => {
  assert.equal(allBlocked({ exclusions: ["a", "b"] }, ["a", "b", "a"]), true);
  assert.equal(allBlocked({ exclusions: ["a"] }, ["a", "b"]), false);
  assert.equal(allBlocked({}, []), false);
});
