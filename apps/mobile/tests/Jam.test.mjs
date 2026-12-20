import { test } from "node:test";
import assert from "node:assert/strict";
import { actionQueue, moveBy, removal } from "../src/features/social/actions.ts";
import { jamFollower, songsAhead } from "../src/features/social/follow.ts";

const tick = () => new Promise(resolve => setImmediate(resolve));
const jam = (...ids) => ({ queue: ids.map(entryId => ({ entryId })) });

test("quick Jam taps go out one at a time, in order, also after one fails", async () => {
  const busy = [], sent = [], gates = [];
  const queue = actionQueue(on => busy.push(on));
  const send = name => queue.run(() => {
    sent.push(name);
    return new Promise((resolve, reject) => gates.push({ resolve, reject }));
  });
  const first = send("a"), second = send("b"), third = send("c");
  await tick();
  assert.deepEqual(sent, ["a"]);
  gates[0].resolve(1);
  assert.equal(await first, 1);
  await tick();
  gates[1].reject(new Error("refused"));
  await assert.rejects(second, /refused/);
  await tick();
  gates[2].resolve(3);
  assert.equal(await third, 3);
  assert.deepEqual(sent, ["a", "b", "c"]);
  assert.deepEqual(busy, [true, false]);
});

test("dropped taps never go out and don't hold up the next ones", async () => {
  const busy = [], sent = [];
  const queue = actionQueue(on => busy.push(on));
  let finish;
  const stuck = queue.run(() => new Promise(resolve => { finish = resolve; }));
  const waiting = queue.run(async () => sent.push("old"));
  await tick();
  assert.equal(queue.clear(), 2);
  assert.equal(queue.clear(), 0);
  await queue.run(async () => sent.push("new"));
  finish();
  await stuck;
  assert.equal(await waiting, null);
  assert.deepEqual(sent, ["new"]);
  assert.deepEqual(busy, [true, false, true, false]);
});

test("moves and removals follow the tapped song in a queue that has changed", () => {
  assert.deepEqual(moveBy(3, -1)(jam(1, 2, 3)), { op: "move", entryId: 3, toIndex: 1 });
  assert.deepEqual(moveBy(3, -1)(jam(1, 3, 2)), { op: "move", entryId: 3, toIndex: 0 });
  assert.equal(moveBy(3, -1)(jam(3, 1, 2)), null);
  assert.equal(moveBy(3, 1)(jam(1, 2, 3)), null);
  assert.equal(moveBy(9, 1)(jam(1, 2)), null);
  assert.deepEqual(removal(2)(jam(1, 2)), { op: "remove", entryId: 2 });
  assert.equal(removal(2)(jam(1)), null);
});

// Songs of 100 seconds; the server's clock and the phone's agree.
const song = entryId => ({ entryId, trackId: `t${entryId}`, title: "", artist: "", artworkUrl: null, durationSec: 100, addedBy: {} });
const live = (ids, entryId, at, playing = true, positionMs = 0) =>
  ({ id: "j", queue: ids.map(song), playback: { entryId, playing, positionMs, updatedAtMs: at } });
const local = (queued, position, more) =>
  ({ entryId: queued[0], queued, position, duration: 100, playing: true, loading: false, failed: false, ...more });

function joined(ids = [1, 2, 3]) {
  const follower = jamFollower(), view = live(ids, ids[0], 0);
  assert.deepEqual(follower.step(view, local([9], 12), 5000, 5000), { load: { position: 5, playing: true } });
  return { view, step: (jam, player, now) => follower.step(jam, player, now, now), follower };
}

test("a phone that moved on by itself reports the finished song once and keeps playing", () => {
  const { view, step } = joined();
  assert.deepEqual(step(view, local([1, 2, 3], 99.6), 99700), {});
  assert.deepEqual(step(view, local([2, 3], 0, { loading: true }), 100100), { ended: 1 });
  assert.deepEqual(step(view, local([2, 3], 0.4), 100600), {});
  // The report got lost: ask again, and don't go back to the old song.
  assert.deepEqual(step(view, local([2, 3], 5), 105200), { ended: 1 });
  assert.deepEqual(step(live([1, 2, 3], 2, 105300), local([2, 3], 5.2), 105400), { seek: 0.1 });
  // Songs added meanwhile line up behind this one.
  assert.deepEqual(step(live([1, 2, 3, 4], 2, 105300), local([2, 3], 3), 108300), { tail: true });
});

test("someone else finishing first doesn't cut off the last second, but a skip does", () => {
  const ending = joined();
  ending.step(ending.view, local([1, 2, 3], 98.5), 98600);
  assert.deepEqual(ending.step(live([1, 2, 3], 2, 99000), local([1, 2, 3], 99), 99100), {});
  assert.deepEqual(ending.step(live([1, 2, 3], 2, 99000), local([2, 3], 0), 99900), { seek: 0.9 });
  const skipped = joined();
  assert.deepEqual(skipped.step(live([1, 2, 3], 3, 40000), local([1, 2, 3], 40), 40200), { load: { position: 0.2, playing: true } });
});

test("the last song ends the Jam's playback without starting over", () => {
  const { view, step } = joined([1]);
  step(view, local([1], 99.6), 99700);
  assert.deepEqual(step(view, local([1], 0, { playing: false }), 100100), { ended: 1 });
  assert.deepEqual(step(view, local([1], 0, { playing: false }), 100600), {});
  assert.deepEqual(step(live([1], 1, 100700, false), local([1], 0, { playing: false }), 100800), {});
});

test("pausing from the lock screen lasts until it is played again, also into the next song", () => {
  const { view, step, follower } = joined();
  step(view, local([1, 2, 3], 30), 30000);
  assert.deepEqual(step(view, local([1, 2, 3], 30, { playing: false }), 30500), {});
  assert.equal(follower.held, true);
  assert.deepEqual(step(view, local([1, 2, 3], 30, { playing: false }), 40000), {});
  const next = live([1, 2, 3], 2, 50000);
  assert.deepEqual(step(next, local([1, 2, 3], 30, { playing: false }), 50100), { load: { position: 0.1, playing: false } });
  follower.rejoin();
  assert.deepEqual(step(next, local([2, 3], 0.1, { playing: false }), 60000), { toggle: true, seek: 10 });
  assert.equal(follower.held, false);
});

test("headphones coming out between two songs keeps the next one quiet", () => {
  const { view, step, follower } = joined();
  step(view, local([1, 2, 3], 99.6), 99700);
  step(view, local([2, 3], 0, { loading: true }), 100100);
  step(view, local([2, 3], 0, { loading: true, playing: false }), 100200);
  assert.equal(follower.held, true);
  assert.deepEqual(step(live([1, 2, 3], 2, 100200), local([2, 3], 0, { playing: false }), 103000), {});
});

test("a song that breaks off is not a pause: the next one still plays", () => {
  const { view, step, follower } = joined();
  step(view, local([1, 2, 3], 30), 30000);
  const broken = local([1, 2, 3], 30, { playing: false, failed: true });
  assert.deepEqual(step(view, broken, 30500), {});
  assert.equal(follower.held, false);
  assert.deepEqual(step(view, broken, 40000), {});
  follower.retry();
  assert.deepEqual(step(view, broken, 40500), { toggle: true, seek: 40.5 });
  assert.deepEqual(step(view, broken, 44000).toggle, undefined);
  assert.deepEqual(step(view, broken, 101100), { ended: 1 });
  assert.deepEqual(step(live([1, 2, 3], 2, 101200), broken, 101300), { load: { position: 0.1, playing: true } });
});

test("a quiet phone moves the Jam on only when nobody else does", () => {
  const follower = jamFollower(), view = live([1, 2], 1, 0);
  assert.deepEqual(follower.watch(view, 105000, 105000), {});
  assert.deepEqual(follower.watch(view, 111000, 111000), { ended: 1 });
  assert.deepEqual(follower.watch(view, 111500, 111500), {});
  assert.deepEqual(follower.watch(live([1, 2], 1, 0, false), 130000, 130000), {});
});

test("the Jam pausing, seeking and resuming reaches the player", () => {
  const { step } = joined();
  const paused = live([1, 2], 1, 20000, false, 20000);
  assert.deepEqual(step(paused, local([1, 2], 20.2), 20100), { toggle: true });
  assert.deepEqual(step(paused, local([1, 2], 20.2, { playing: false }), 21000), {});
  assert.deepEqual(step(live([1, 2], 1, 30000, true, 60000), local([1, 2], 20.2, { playing: false }), 30100), { toggle: true, seek: 60.1 });
  assert.deepEqual(step({ ...paused, queue: [], playback: { ...paused.playback, entryId: null } }, local([1], 60), 31000), { toggle: true });
  assert.equal(songsAhead(live(Array.from({ length: 40 }, (_, i) => i), 10, 0)).length, 25);
});
