import assert from "node:assert/strict";
import test from "node:test";
import { libraryEntries, libraryFilters } from "./library-rail";

const none = { playlists: [], pins: [], blends: [], albums: [], stations: [], artists: [] };

test("catalog albums open the catalog page, library albums the library page", () => {
  const album = (id: string) => ({ id, title: "Album", artist: "Artist", artworkUrl: null, savedAt: "2026-01-02" });
  const entries = libraryEntries({ ...none, albums: [album("MPREb_abc123"), album("some-id")], pins: [{ kind: "album", id: "some-id" }] });
  assert.equal(entries[0]!.href, "/app/album/MPREb_abc123");
  assert.match(entries[1]!.href, /^\/app\/library\/albums\//);
  assert.deepEqual(entries.map(({ pinned }) => pinned), [false, true]);
});

test("a filter for blends or stations waits for the first one", () => {
  assert.deepEqual(libraryFilters([]).map(({ id }) => id), ["playlists", "albums", "artists"]);
  const artist = libraryEntries({ ...none, artists: [{ id: "UC1", name: "Artist", thumbnailUrl: null, followedAt: "2026-01-02" }] })[0]!;
  assert.ok(libraryFilters([{ ...artist, kind: "station" }]).some(({ id }) => id === "stations"));
});
