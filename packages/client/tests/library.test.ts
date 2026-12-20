import assert from "node:assert/strict";
import test from "node:test";
import { coverUrls, pinnedIn, pinPath, sortLibrary, timeMs, type LibraryEntry } from "../src/library";

const entry = (title: string, kind: LibraryEntry["kind"], at: number, pinned = false): LibraryEntry => ({ title, kind, subtitle: kind, pinned, at });
const all = [entry("Roadtrip", "playlist", 5), entry("Blue", "album", 9), entry("Abba", "artist", 7), entry("Old", "station", 0), entry("Duo", "blend", 8), entry("Gym", "playlist", 1, true)];
const titles = (list: LibraryEntry[]) => list.map((item) => item.title);

test("Recents mixes kinds by date, with pins first and undated last", () => {
  assert.deepEqual(titles(sortLibrary(all, "all", "recent", "")), ["Gym", "Blue", "Duo", "Abba", "Roadtrip", "Old"]);
  assert.equal(all[0]!.title, "Roadtrip", "the input is not reordered");
});
test("filters by kind and search, and sorts by title", () => {
  assert.deepEqual(titles(sortLibrary(all, "albums", "recent", "")), ["Blue"]);
  assert.deepEqual(titles(sortLibrary(all, "all", "recent", " ROAD ")), ["Roadtrip"]);
  assert.deepEqual(titles(sortLibrary(all, "all", "alpha", "")), ["Gym", "Abba", "Blue", "Duo", "Old", "Roadtrip"]);
});
test("missing or invalid dates count as oldest", () => {
  assert.equal(timeMs("2026-01-02T00:00:00.000Z"), Date.UTC(2026, 0, 2));
  for (const value of [null, undefined, "", "soon"]) assert.equal(timeMs(value), 0);
});
test("a playlist cover is its own picture, four albums, or the first album", () => {
  const albums = ["a", "b", "c", "d", "e"];
  assert.deepEqual(coverUrls({ artworkUrl: "mine", artworkUrls: albums }), ["mine"]);
  assert.deepEqual(coverUrls({ artworkUrl: null, artworkUrls: albums }), ["a", "b", "c", "d"]);
  assert.deepEqual(coverUrls({ artworkUrl: null, artworkUrls: ["a", "b", "c"] }), ["a"]);
  assert.deepEqual(coverUrls({ artworkUrl: null }), [], "an older server sends no albums");
});
test("pins match by kind and id, and an older server has none", () => {
  const pinned = pinnedIn([{ kind: "album", id: "a" }]);
  assert.deepEqual([pinned("album", "a"), pinned("artist", "a"), pinnedIn(undefined)("album", "a")], [true, false, false]);
  assert.equal(pinPath("station", "a/b"), "pins/station/a%2Fb");
});
