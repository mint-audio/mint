import assert from "node:assert/strict";
import test from "node:test";
import { inOrder, mixOrder, needsMore, pickNext, shuffleSongs } from "../src/queue";

const songs = (...ids: (string | number)[]) => ids.map((id) => ({ id: String(id) }));
const ids = (list: { id: string }[]) => list.map((song) => song.id);

test("autoplay steps in only near the end of a playing queue that doesn't repeat", () => {
  assert.ok(needsMore({ playing: true, repeat: 0, remaining: 0 }));
  assert.ok(needsMore({ playing: true, repeat: 0, remaining: 1 }));
  assert.ok(!needsMore({ playing: true, repeat: 0, remaining: 2 }));
  assert.ok(!needsMore({ playing: false, repeat: 0, remaining: 0 }));
  for (const repeat of [1, 2]) assert.ok(!needsMore({ playing: true, repeat, remaining: 0 }));
});

test("autoplay picks songs the queue hasn't had, each once and best first", () => {
  assert.deepEqual(ids(pickNext(songs("a", "b", "b", "c", "d"), songs("a"), 2)), ["b", "c"]);
  assert.deepEqual(pickNext([], songs("a"), 3), []);
});

test("a small library brings back older songs, never the last 25", () => {
  const queue = songs(...Array.from({ length: 30 }, (_, i) => i));
  assert.deepEqual(ids(pickNext(songs(29, 5, 4, 0, "new"), queue, 3)), ["new", "4", "0"]);
  assert.deepEqual(pickNext(songs(29), queue, 3), []);
});

test("shuffle keeps every song and spreads artists, or albums when there is one artist", () => {
  const list = (field: "artist" | "album") => Array.from({ length: 40 }, (_, i) => ({ id: i, artist: "One", album: "One", [field]: ["A", "B", "C", "D"][i % 4]! }));
  for (const field of ["artist", "album"] as const) for (let round = 0; round < 20; round++) {
    const order = shuffleSongs(list(field));
    assert.equal(new Set(order.map((song) => song.id)).size, 40);
    // Every tenth of the list holds about one song of each, so no name fills a stretch of it.
    for (let i = 0; i + 5 <= 40; i++) assert.ok(new Set(order.slice(i, i + 5).map((song) => song[field])).size > 1);
  }
  assert.deepEqual(shuffleSongs([]), []);
});

test("a mix keeps every song, repeats and late additions included", async () => {
  const list = songs("a", "b", "c", "b", "new");
  assert.deepEqual(ids(inOrder(list, ["c", "gone", "b", "a", "b"])), ["c", "b", "a", "b", "new"]);
  const asked: unknown[] = [];
  const order = await mixOrder(songs(...Array.from({ length: 600 }, (_, i) => i)), async (_path, body) => { asked.push(body); return { ids: ["2", "1"] }; });
  assert.deepEqual(order, ["2", "1"]);
  assert.equal((asked[0] as { size: number }).size, 500);
  assert.deepEqual(await mixOrder(songs("a", "b"), async () => assert.fail("too few songs to mix")), ["a", "b"]);
});
