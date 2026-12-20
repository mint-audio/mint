import assert from "node:assert/strict";
import test from "node:test";
import { artistPlayerId, creditedArtists, playerItemSchema, trackPlayerItem } from "../src/playback.ts";

test("a song keeps its explicit mark on its way to the player, and older servers may leave it out", () => {
  const song = { id: "a", title: "Song", artist: "Band", album: null, artworkUrl: "" };
  assert.equal(playerItemSchema.parse(trackPlayerItem({ ...song, explicit: true })).explicit, true);
  assert.equal(playerItemSchema.parse(trackPlayerItem(song)).explicit, undefined);
});

test("everybody credited on a song has a page of their own", () => {
  const ids = (track: Parameters<typeof creditedArtists>[0]) => creditedArtists(track).map(({ name, id }) => `${name}=${id}`);
  const own = artistPlayerId;
  assert.deepEqual(ids({ artist: "100 gecs, Skrillex", artistId: own("100 gecs") }), [`100 gecs=${own("100 gecs")}`, `Skrillex=${own("Skrillex")}`]);
  assert.deepEqual(ids({ artist: "A & B", artistId: "UCa", artistIds: ["UCa", "UCb"] }), ["A=UCa", "B=UCb"]);
  assert.deepEqual(ids({ artist: "Earth, Wind & Fire", artistId: "UCe", artistIds: ["UCe"] }), ["Earth, Wind & Fire=UCe"]);
  assert.deepEqual(ids({ artist: "Tyler, The Creator" }), [`Tyler, The Creator=${own("Tyler, The Creator")}`]);
  assert.deepEqual(ids({ artist: "" }), []);
});
