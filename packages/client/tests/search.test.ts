import assert from "node:assert/strict";
import { test } from "node:test";
import { findPlaylists, lyricMatches, lyricsSearchPath, pickSubtitle, pickVideo, recentPicks, songCredits, songSearch, withPick, type RecentPick } from "../src/search";

const pick = (id: string, kind: RecentPick["kind"] = "song"): RecentPick => ({ id, kind, title: id, subtitle: "Band", thumb: null });

test("opening something again moves it up, and odd stored picks are dropped", () => {
  let picks = recentPicks([pick("a"), { id: 1 }, null, { ...pick("b", "artist"), href: "/app/artist/b" }]);
  assert.deepEqual(picks.map(({ id }) => id), ["a", "b"]);
  picks = withPick(withPick(picks, pick("b")), pick("a"));
  assert.deepEqual(picks.map(({ id, kind }) => id + kind), ["asong", "bsong", "bartist"]);
  for (let i = 0; i < 20; i++) picks = withPick(picks, pick(String(i)));
  assert.equal(picks.length, 12);
  assert.deepEqual(recentPicks("nope"), []);
  assert.equal(pickSubtitle(pick("a")), "Song · Band");
  assert.equal(pickSubtitle(pick("a", "artist")), "Artist");
  assert.equal(pickVideo(pick("9qnqYL0eNNI")), "9qnqYL0eNNI");
  assert.equal(pickVideo(pick("00000000-0000-4000-8000-000000000001")), null);
});

test("playlists match by the start of their words", () => {
  const lists = ["Late night drive", "Drive", "Élan", "Overdrive"].map((title) => ({ title }));
  assert.deepEqual(findPlaylists(lists, "driv").map(({ title }) => title), ["Drive", "Late night drive"]);
  assert.deepEqual(findPlaylists(lists, "elan").map(({ title }) => title), ["Élan"]);
  assert.deepEqual(findPlaylists(lists, " !"), []);
});

test("only a few words or more are searched as lyrics", () => {
  assert.equal(lyricsSearchPath("daft punk"), "");
  assert.equal(lyricsSearchPath("hello from the"), "/api/player/lyrics/search?q=hello%20from%20the");
  const item = { id: "a", type: "track", title: "Song" };
  assert.deepEqual(lyricMatches({ songs: [{ item, line: "Hello", positionMs: 5 }, { item, line: "Hi", positionMs: null }, { item: {}, line: "x" }, null] })
    .map(({ positionMs }) => positionMs), [5, null]);
  assert.deepEqual(lyricMatches({ error: "old server" }), []);
});

test("a song's own search fits the server's limit, and credits without names are left out", () => {
  assert.equal(songSearch("Yellow ", " Coldplay"), "Yellow Coldplay");
  assert.ok(new TextEncoder().encode(songSearch("𠀀".repeat(90), "x")).length <= 256);
  assert.deepEqual(songCredits({ credits: [{ role: "Written by", names: ["A"] }, { role: "Produced by", names: [] }, null] }), [{ role: "Written by", names: ["A"] }]);
  assert.deepEqual(songCredits(null), []);
});
