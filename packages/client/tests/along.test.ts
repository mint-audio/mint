import assert from "node:assert/strict";
import test from "node:test";
import { createAlong, measureClock, type AlongReport } from "../src/along";

const SERVER = 5000;
const tick = () => new Promise((resolve) => setImmediate(resolve));
async function room() {
  let now = 1_000_000;
  const along = createAlong({ ask: async () => now + SERVER, rough: () => now + SERVER, now: () => now });
  const report = (patch: Partial<AlongReport> = {}): AlongReport => ({ id: "tv", playing: true, time: 0, duration: 200, trackId: "a", nextId: "b",
    reportedAt: now + SERVER, startedAt: now + SERVER, ...patch });
  along.join(); await tick();
  return { along, report, wait(ms: number) { now += ms; }, get now() { return now; } };
}
const idle = { trackId: null, nextId: null, position: 0, duration: 0, playing: false, loading: false };
const playing = { trackId: "a", nextId: "b", position: 0, duration: 200, playing: true, loading: false };

test("the clock comes from the quickest answer", async () => {
  let now = 0;
  const trips = [400, 20, 300];
  const offset = await measureClock(async () => { const trip = trips.shift()!; now += trip; return now - trip * 0.1 + 1000; }, () => now, 3);
  assert.equal(offset, 1008);
});

test("it loads the song and the next one where the other device is, once", async () => {
  const { along, report, wait } = await room();
  along.hear(report());
  wait(12_000);
  assert.deepEqual(along.step("me", idle), { load: { ids: ["a", "b"], position: 12, playing: true } });
  assert.deepEqual(along.step("me", idle), {});
});

test("simulated players end up together, whatever a jump costs", async () => {
  const { along, report, wait } = await room();
  along.hear(report());
  wait(12_000);
  along.step("me", idle);
  let position = 11.2, speed = 1, last = 12;
  for (let i = 0; i < 200; i++) {
    if (i % 20 === 0) along.hear(report({ time: last, startedAt: 1_000_000 + SERVER }));
    wait(250); last += 0.25; position += 0.25 * speed;
    const step = along.step("me", { ...playing, position });
    if (step.seek !== undefined) position = step.seek - 0.4;
    if (step.speed) speed = step.speed;
    assert.ok(speed >= 0.96 && speed <= 1.04 && !step.load && !step.leave);
  }
  assert.ok(Math.abs(position - last) < 0.04, `${position - last}`);
  assert.equal(speed, 1);
});

test("a changed next song is asked for once, and again only much later", async () => {
  const { along, report, wait } = await room();
  along.hear(report({ nextId: "c" }));
  assert.equal(along.step("me", playing).next, "c");
  wait(250);
  assert.equal(along.step("me", { ...playing, position: 0.25 }).next, undefined);
  wait(10_000);
  assert.equal(along.step("me", { ...playing, position: 10.25 }).next, "c");
});

test("pausing the leading device pauses this one; pausing this one ends playing along", async () => {
  const { along, report, wait } = await room();
  along.hear(report());
  along.step("me", playing);
  wait(500);
  along.hear(report({ playing: false, time: 0.5, startedAt: null }));
  assert.equal(along.step("me", { ...playing, position: 0.5 }).toggle, true);
  wait(3000);
  assert.deepEqual(along.step("me", { ...playing, playing: false, position: 0.5 }), {});
  along.hear(report({ time: 0.5 }));
  assert.equal(along.step("me", { ...playing, playing: false, position: 0.5 }).toggle, true);
  along.step("me", playing);
  assert.deepEqual(along.step("me", { ...playing, playing: false, position: 1 }), { leave: true });
});

test("a song that moved on by itself is left alone until the other device says so", async () => {
  const { along, report, wait } = await room();
  along.hear(report({ duration: 10 }));
  wait(9500);
  assert.deepEqual(along.step("me", { ...playing, trackId: "b", nextId: null }), {});
  along.hear(report({ trackId: "c", nextId: null, reportedAt: 2_000_000 }));
  assert.deepEqual(along.step("me", { ...playing, trackId: "b", nextId: null }).load?.ids, ["c"]);
});

test("only another device playing along makes this one tell when its song began", async () => {
  const { along, report } = await room();
  along.leave();
  assert.equal(along.startedAt("me", 10, true), null);
  along.hear(report({ id: "kitchen", along: true }));
  assert.equal(along.startedAt("me", 10, true), 1_000_000 - 10_000 + SERVER);
  assert.equal(along.startedAt("kitchen", 10, true), null);
});

test("with nothing left to follow it stops after a while", async () => {
  const { along, report, wait } = await room();
  along.hear(report());
  wait(26_000);
  assert.deepEqual(along.step("me", playing), {});
  wait(16_000);
  assert.deepEqual(along.step("me", playing), { leave: true });
});

test("another member leads instead, and is not mistaken for a device of this account", async () => {
  let now = 1_000_000, says: Omit<AlongReport, "id"> | null = null, asked = 0;
  const along = createAlong({ ask: async () => now, rough: () => now, now: () => now, member: async () => { asked++; return says; } });
  const theirs = (patch = {}) => ({ playing: true, time: 30, duration: 200, trackId: "x", nextId: "y", reportedAt: now, startedAt: null, ...patch });
  along.hear({ id: "tv", playing: true, time: 0, duration: 200, trackId: "a", reportedAt: now });
  says = theirs();
  along.join("ada");
  assert.deepEqual([along.on, along.device, along.person, along.joined("me"), along.quiet], [true, false, "ada", false, false]);
  assert.deepEqual(along.step("me", idle), {});
  await tick();
  assert.deepEqual(along.step("me", idle).load, { ids: ["x", "y"], position: 30, playing: true });
  assert.equal(asked, 1);
  now += 3000;
  says = theirs({ playing: false, time: 33 });
  const here = { trackId: "x", nextId: "y", position: 33, duration: 200, playing: true, loading: false };
  along.step("me", here); await tick();
  assert.equal(along.step("me", here).toggle, true);
  // They stop sharing: after a short wait this player is on its own again.
  now += 3000; says = null;
  along.step("me", { ...here, playing: false }); await tick();
  assert.deepEqual(along.step("me", { ...here, playing: false }), {});
  now += 16_000;
  assert.deepEqual(along.step("me", { ...here, playing: false }), { leave: true });
  along.leave();
  assert.equal(along.person, null);
});

test("a late answer about someone else is ignored", async () => {
  const waiting: ((value: null) => void)[] = [];
  const along = createAlong({ ask: async () => 0, rough: () => 0, now: () => 0, member: () => new Promise((resolve) => { waiting.push(resolve); }) });
  along.join("ada"); along.step("me", idle);
  along.join("bo"); along.step("me", idle);
  assert.equal(waiting.length, 2);
  along.join();
  waiting.forEach((resolve) => resolve(null));
  await tick();
  assert.deepEqual([along.device, along.person, along.found], [true, null, false]);
});
