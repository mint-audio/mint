import assert from "node:assert/strict";
import { test } from "node:test";
import { applyDeviceQueueEdit, createDeviceQueue, deviceQueueEntry, deviceQueueMoveAfter, type DeviceQueueEdit } from "../src/device-queue";

const id = (n: number) => `12345678-1234-4234-8234-${String(n).padStart(12, "0")}`;
const settle = () => new Promise((resolve) => setTimeout(resolve));

test("an edit names a place in the whole queue and the song expected there", () => {
  assert.equal(deviceQueueEntry([id(1), id(2)], 40, 41, id(2)), 1);
  assert.throws(() => deviceQueueEntry([id(1), id(2)], 40, 41, id(1)), /changed/);
  assert.throws(() => deviceQueueEntry([id(1)], 40, 39, id(1)), /changed/);
});

test("edits are shown the way the device will make them", () => {
  const queue = { index: 5, total: 9, trackIds: [1, 2, 3, 4].map(id) };
  const order = (edit: DeviceQueueEdit) => { const next = applyDeviceQueueEdit(queue, edit); return [next.index, next.total, next.trackIds.map((value) => Number(value.slice(-2)))]; };
  assert.deepEqual(order({ action: "remove", index: 6, trackId: id(2) }), [5, 8, [1, 3, 4]]);
  assert.deepEqual(order({ action: "move", index: 8, trackId: id(4), before: 6 }), [5, 9, [1, 4, 2, 3]]);
  assert.deepEqual(order({ action: "move", index: 6, trackId: id(2), before: 8 }), [5, 9, [1, 3, 2, 4]]);
  assert.deepEqual(order({ action: "play", index: 7, trackId: id(3) }), [7, 9, [3, 4]]);
  assert.deepEqual(order({ action: "clear" }), [5, 6, [1]]);
  assert.deepEqual(order({ action: "remove", index: 6, trackId: id(3) }), [5, 9, [1, 2, 3, 4]], "a queue that moved on stays as it is");
});

test("a slow connection still gets its queue, and late answers never replace newer ones", async () => {
  const answers: ((queue: object) => void)[] = [];
  const queue = createDeviceQueue({ read: () => new Promise((resolve) => answers.push(resolve)), songs: async (ids) => ids.map((value) => ({ id: value })), send: async () => undefined });
  const answer = (n: number, total: number) => { answers[n]!({ index: 0, total, trackIds: [id(1)] }); return settle(); };
  const total = () => queue.view("phone", id(1))?.total;
  for (let i = 0; i < 3; i++) void queue.refresh("phone");
  await answer(0, 10);
  assert.equal(total(), 10, "the next questions were asked before this answer came");
  await answer(2, 12);
  await answer(1, 11);
  assert.equal(total(), 12);
  void queue.refresh("phone");
  await queue.edit("phone", { action: "clear" });
  await answer(3, 13);
  assert.equal(total(), 1, "asked before the edit");
});

test("the shown queue follows the playing song, takes edits at once and returns to the device's queue", async () => {
  let remote = { index: 0, total: 3, trackIds: [1, 2, 3].map(id) };
  let refuse = false, offline = false;
  const queue = createDeviceQueue({
    read: async () => { if (offline) throw new Error("offline"); return remote; },
    songs: async (ids) => ids.filter((value) => value !== id(3)).map((value) => ({ id: value })),
    send: async (_device, edit) => { await settle(); if (refuse) throw new Error("no"); remote = applyDeviceQueueEdit(remote, edit); },
  });
  const places = (track: number) => queue.view("phone", id(track))?.items.map((item) => item.position);
  assert.equal(places(1), undefined);
  await queue.refresh("phone");
  assert.deepEqual(places(1), [0, 1], "a song that cannot be shown keeps its place");
  assert.equal(queue.view("phone", id(2))?.index, 1, "the next song needs no new answer");
  assert.equal(queue.view("laptop", id(1)), null);

  const first = queue.edit("phone", { action: "remove", index: 1, trackId: id(2) });
  assert.deepEqual(places(1), [0]);
  await queue.refresh("phone");
  assert.deepEqual(places(1), [0], "an answer from before the edit is ignored");
  await first; await settle();
  assert.equal(queue.view("phone", id(1))?.total, 2);

  refuse = true;
  await assert.rejects(queue.edit("phone", { action: "clear" }));
  await settle();
  assert.equal(queue.view("phone", id(1))?.total, 2, "a refused edit is undone");

  offline = true;
  await queue.refresh("phone");
  assert.equal(queue.failed("phone"), true);
  assert.equal(queue.view("phone", id(1))?.total, 2, "the last known queue stays visible");
  offline = false;
  await queue.refresh("phone");
  assert.equal(queue.failed("phone"), false);
});

test("a song can move to the very end of another device's queue", () => {
  const ids = ["a", "b", "c", "d"], queue = { index: 5, total: 9, trackIds: ids };
  const row = (at: number) => ({ index: 5 + at, trackId: ids[at]! });
  const after = (from: number) => deviceQueueMoveAfter(row(from), row(3)).reduce(applyDeviceQueueEdit, queue).trackIds.join("");
  assert.equal(after(1), "acdb");
  assert.equal(after(2), "abdc");
});
