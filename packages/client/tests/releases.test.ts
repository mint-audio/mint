import assert from "node:assert/strict";
import { test } from "node:test";
import { artistReleases, filterReleases, mayHaveMore, releaseLabel } from "../src/releases";

const release = (title: string, year: string | null, album_type: string | null) => ({ title, year, album_type });
const titles = (items: { title: string }[]) => items.map((item) => item.title);

test("the latest release is the newest of any kind, and the rest split into albums and singles", () => {
  const { latest, albums, singles } = artistReleases([
    release("Old", "2019", "album"), release("Unknown", null, null), release("New single", "2025", "single"),
    release("Same year", "2025", "album"), release("Short", "2021", "ep"),
  ]);
  assert.equal(latest?.title, "New single");
  assert.deepEqual(titles(albums), ["Old", "Unknown", "Same year"]);
  assert.deepEqual(titles(singles), ["Short"]);
});

test("nothing is called the latest release when no year is known", () => {
  const { latest, albums } = artistReleases([release("One", null, "album"), release("Two", null, null)]);
  assert.equal(latest, undefined);
  assert.deepEqual(titles(albums), ["One", "Two"]);
});

const row = (album_type: string | null, count = 1) => Array.from({ length: count }, () => ({ kind: "album", album_type, year: "2024" }));

test("singles and EPs go together and one kind alone is never filtered away", () => {
  const items = [...row("album"), ...row("single"), ...row("ep"), ...row(null)];
  assert.deepEqual(filterReleases(items, "single").map((item) => item.album_type), ["single", "ep"]);
  assert.deepEqual(filterReleases(items, "album").map((item) => item.album_type), ["album", null]);
  assert.equal(filterReleases(row("single", 3), "album").length, 3);
  assert.equal(releaseLabel({ album_type: "ep", year: "2024" }), "EP · 2024");
  assert.equal(releaseLabel({}), "Album");
});

test("a full row of either kind may have more behind it", () => {
  assert.equal(mayHaveMore([...row("album", 9), ...row("single", 9)]), false);
  assert.equal(mayHaveMore([...row("album", 2), ...row("single", 10)]), true);
  assert.equal(mayHaveMore([...row("album", 10)]), true);
  assert.equal(mayHaveMore(Array.from({ length: 20 }, () => ({ kind: "song" }))), false);
});
