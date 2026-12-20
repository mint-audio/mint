import assert from "node:assert/strict";
import test from "node:test";
import { downloadExtras } from "../src/features/library/extras.ts";
import { HttpError } from "../src/services/transport.ts";

const settle = () => new Promise(resolve => setTimeout(resolve, 5));
const day = 86400000;

function phone(...ids) {
  const records = new Map(), world = { ready: true, offline: false, time: day, asked: [], covers: [], levels: {}, broken: undefined };
  world.tracks = ids.map(id => ({ id, title: id, artist: "Sol", thumb: `cover-${id}` }));
  world.open = () => downloadExtras({
    read: key => structuredClone(records.get(key)), write: (key, value) => records.set(key, structuredClone(value)),
    request: async path => {
      world.asked.push(path.replace("/api/player/", ""));
      if (world.broken) throw world.broken;
      const result = path.includes("lyrics") ? { lyrics: null } : { result: world.levels[path.split("/").at(-1)] ?? null };
      records.set(`get:${path}`, result);
      return result;
    },
    tracks: () => world.tracks, covers: () => ["list"], cover: async path => { world.covers.push(path); return true; },
    offline: () => world.offline, ready: () => world.ready, now: () => world.time, pause: async () => {},
  });
  world.state = () => records.get("downloadExtras");
  return world;
}

test("a complete song is asked for once; one without a level is asked again a day later", async () => {
  const world = phone("a", "b");
  world.levels.a = { integratedLufs: -9 };
  world.open().wake();
  await settle();
  assert.deepEqual(world.asked, ["lyrics/a", "analysis/a", "lyrics/b", "analysis/b"]);
  assert.deepEqual(world.covers, ["list", "cover-a", "cover-b"]);
  assert.deepEqual(world.state(), { a: 0, b: day });
  world.open().wake();
  await settle();
  assert.equal(world.asked.length, 4);
  world.time += day;
  world.levels.b = { integratedLufs: -12 };
  world.tracks = world.tracks.slice(1);
  world.open().wake();
  await settle();
  assert.deepEqual(world.asked.slice(4), ["analysis/b"]);
  assert.deepEqual(world.state(), { b: 0 });
});

test("waiting for Wi-Fi holds older songs back, not the one just saved by hand", async () => {
  const world = phone("a", "b");
  world.ready = false;
  const extras = world.open();
  extras.wake();
  await settle();
  assert.deepEqual(world.asked, []);
  extras.add(world.tracks[1]);
  await settle();
  assert.deepEqual(world.asked, ["lyrics/b", "analysis/b"]);
});

test("a busy or missing server doesn't count as an answer, and doesn't hold up other songs", async () => {
  for (const error of [new HttpError(429, ""), new HttpError(503, ""), new Error("Network")]) {
    const world = phone("a", "b");
    world.broken = error;
    const extras = world.open();
    extras.wake();
    await settle();
    assert.deepEqual([world.asked, world.state()], [["lyrics/a", "lyrics/b"], undefined]);
    world.broken = undefined;
    world.time += 3600000;
    extras.wake();
    await settle();
    assert.deepEqual(Object.keys(world.state()), ["a", "b"]);
  }
  const world = phone("a");
  world.offline = true;
  world.open().wake();
  await settle();
  assert.deepEqual(world.asked, []);
});
