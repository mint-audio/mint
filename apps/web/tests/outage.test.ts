import assert from "node:assert/strict";
import test from "node:test";
import { listConnectableDevices, startDeviceBridge } from "../src/lib/device-client";
import { createOutage, OUTAGE_GRACE, unanswered } from "../src/lib/outage";

test("a restart passes quietly and a long outage is told once", () => {
  let now = 0;
  const outage = createOutage(() => now);
  assert.equal(outage.lasted(), false);
  now = OUTAGE_GRACE - 1;
  assert.equal(outage.lasted(), false);
  outage.over();
  now += 10;
  assert.equal(outage.lasted(), false, "an answer starts the wait again");
  now += OUTAGE_GRACE;
  assert.equal(outage.lasted(), true);
  now += 15_000;
  assert.equal(outage.lasted(), false);
});

test("only a missing answer counts as an outage", () => {
  for (const status of [502, 503, 530, 429]) assert.ok(unanswered(status));
  for (const status of [200, 401, 403, 404]) assert.ok(!unanswered(status));
});

test("device sync says nothing about a proxy's error page", async () => {
  const errors: string[] = [];
  let calls = 0;
  const bridge = startDeviceBridge({
    memberId: "member", storage: null, pollMs: 5, error: (text) => errors.push(text),
    getState: () => ({ trackId: null, time: 0, duration: 0, playing: false, volume: 1, shuffle: false, repeat: 0, queue: [], currentIndex: 0 }) as never,
    execute: async () => {}, applyHandoff: async () => {},
    fetcher: async () => { calls++; return new Response("<!doctype html><title>502</title>", { status: 502 }); },
  });
  await new Promise((resolve) => setTimeout(resolve, 80));
  bridge.dispose();
  assert.ok(calls > 1, "it keeps trying");
  assert.deepEqual(errors, []);
});

test("background device trouble goes to the quiet report, once while it lasts", async () => {
  const errors: string[] = [], quiet: unknown[] = [];
  const bridge = startDeviceBridge({
    memberId: "member", storage: null, pollMs: 5, error: (text) => errors.push(text), quiet: (error) => quiet.push(error),
    getState: () => ({ trackId: null, time: 0, duration: 0, playing: false, volume: 1, shuffle: false, repeat: 0, queue: [], currentIndex: 0 }) as never,
    execute: async () => {}, applyHandoff: async () => {},
    fetcher: async () => Response.json({ error: "No" }, { status: 400 }),
  });
  await new Promise((resolve) => setTimeout(resolve, 60));
  bridge.dispose();
  assert.deepEqual([errors.length, quiet.length], [0, 1]);
});

test("a recent list without an empty idle device saves a look, and music only goes by a fresh list", async () => {
  const original = globalThis.fetch;
  const peer = (playing: boolean, queueLength: number) => ({ id: "peer", name: "Phone", online: true, lastSeenAt: "", state: { playing, queueLength, volume: 1, trackId: null } });
  const run = async (listed: unknown[], now: unknown[]) => {
    globalThis.fetch = (async () => Response.json(listed)) as typeof fetch;
    let looks = 0, sent = 0;
    const bridge = startDeviceBridge({
      memberId: "member", storage: null, error: () => {},
      getState: () => ({ trackId: "a0000000-0000-4000-8000-000000000001", time: 0, duration: 9, playing: false, volume: 1, shuffle: false, repeat: 0, queue: ["a0000000-0000-4000-8000-000000000001"], currentIndex: 0 }) as never,
      execute: async () => {}, applyHandoff: async () => {},
      fetcher: (async (url: string, init?: RequestInit) => {
        if (init?.method === "GET") { looks++; return Response.json(now); }
        if (url.endsWith("/handoff")) sent++;
        if (url.endsWith("/poll")) await new Promise((resolve) => setTimeout(resolve, 50));
        return Response.json(url === "/api/devices" ? { id: "self", token: "t" } : { command: null });
      }) as typeof fetch,
    });
    await listConnectableDevices();
    await new Promise((resolve) => setTimeout(resolve, 450));
    bridge.dispose();
    return [looks, sent];
  };
  try {
    assert.deepEqual(await run([peer(false, 3)], [peer(false, 0)]), [0, 0]);
    assert.deepEqual(await run([peer(false, 0)], [peer(false, 0)]), [1, 1]);
    assert.deepEqual(await run([peer(false, 0)], [peer(true, 0)]), [1, 0], "it started playing meanwhile");
  } finally { globalThis.fetch = original; }
});
