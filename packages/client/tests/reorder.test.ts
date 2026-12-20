import assert from "node:assert/strict";
import test from "node:test";
import { appendSongs, idBatches, songSort } from "../src/library";
import { heldOrder, landed, landing, moved } from "../src/reorder";

test("a landing names the neighbour that puts the song where it was dropped", () => {
  const keys = ["a", "b", "c", "d"];
  for (let from = 0; from < keys.length; from++) for (let to = 0; to < keys.length; to++) {
    const place = landing(keys, from, to);
    if (from === to) { assert.equal(place, null); continue; }
    const rest = keys.filter((_, index) => index !== from);
    rest.splice(rest.indexOf(place!.neighbor) + (place!.after ? 1 : 0), 0, keys[from]!);
    assert.deepEqual(rest, moved(keys, from, to));
  }
  assert.equal(landing(keys, 0, 4), null);
  assert.equal(landing(keys, 9, 0), null);
});

test("a dropped order shows only while it lists the same songs", () => {
  assert.deepEqual(heldOrder(["a", "b"], ["b", "a"]), ["b", "a"]);
  assert.deepEqual(heldOrder(["a", "c"], ["b", "a"]), ["a", "c"]);
  assert.deepEqual(heldOrder(["a", "b", "c"], ["b", "a"]), ["a", "b", "c"]);
});

test("batches keep the order and never repeat an id", () => {
  assert.deepEqual(idBatches(["a", "b", "a", "c", "d"], 2), [["a", "b"], ["a", "c"], ["d"]]);
  assert.deepEqual(idBatches(["a", "a"], 200), [["a"], ["a"]]);
  assert.deepEqual(idBatches([], 5), []);
});

test("long lists are added in turn, each batch on the playlist as it is then", async () => {
  const ids = Array.from({ length: 1500 }, (_, index) => `s${index}`), sent: [number, number][] = [];
  let revision = 1, conflicts = 1;
  const list = {
    revision: async () => revision,
    append: async (current: number, trackIds: string[]) => {
      if (conflicts-- > 0) { revision++; throw new Error("changed"); }
      assert.equal(current, revision++);
      sent.push([current, trackIds.length]);
    },
    changed: (error: unknown) => (error as Error).message === "changed",
  };
  await appendSongs([...ids, "s0"], list);
  assert.deepEqual(sent, [[2, 1000], [3, 500]]);
  // A lost reply is not retried: the songs may already be in.
  let tries = 0;
  await assert.rejects(appendSongs(["a"], { ...list, append: async () => { tries++; throw new Error("timeout"); } }), /timeout/);
  assert.equal(tries, 1);
});

test("a remembered order is used only where it is offered", () => {
  assert.equal(songSort(false, "recent"), "recent");
  assert.equal(songSort(true, "recent"), "");
  assert.equal(songSort(true, "title"), "title");
  assert.equal(songSort(true, "nonsense"), "");
});

test("a landing gives the whole new order", () => {
  const keys = ["a", "b", "c"];
  for (const [from, to, want] of [[0, 2, "bca"], [2, 0, "cab"], [0, 1, "bac"], [1, 2, "acb"]] as const)
    assert.equal(landed(keys, keys[from]!, landing(keys, from, to)!).join(""), want);
});
