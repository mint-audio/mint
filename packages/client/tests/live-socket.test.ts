import assert from "node:assert/strict";
import test, { type TestContext } from "node:test";
import { openLiveSocket, type LiveStatus } from "../src/live-socket";

class Socket {
  static all: Socket[] = [];
  readyState = 0; sent: string[] = []; answers = true;
  onopen: (() => void) | null = null; onclose: ((event: { code: number }) => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null; onerror: (() => void) | null = null;
  constructor(readonly url: string) { Socket.all.push(this); }
  open() { this.readyState = 1; this.onopen?.(); }
  send(text: string) { this.sent.push(text); if (this.answers) this.onmessage?.({ data: '{"type":"pong"}' }); }
  close() { this.readyState = 3; }
}
const settle = async () => { for (let i = 0; i < 5; i++) await Promise.resolve(); };

async function setup(t: TestContext, ticket: () => Promise<string | null> = async () => "pass&1") {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"] });
  t.mock.method(Math, "random", () => 0);
  const real = Object.getOwnPropertyDescriptor(globalThis, "WebSocket");
  Socket.all = [];
  Object.defineProperty(globalThis, "WebSocket", { value: Socket, configurable: true });
  const events: unknown[] = [], statuses: LiveStatus[] = [];
  let ended = 0;
  const live = openLiveSocket({ url: "ws://mint.test/ws", ticket, onEvent: (event) => events.push(event),
    onStatus: (status) => statuses.push(status), onSessionEnded: () => ended++ });
  t.after(() => { live.close(); if (real) Object.defineProperty(globalThis, "WebSocket", real); else Reflect.deleteProperty(globalThis, "WebSocket"); });
  await settle();
  return { live, events, statuses, ended: () => ended, tick: async (ms: number) => { t.mock.timers.tick(ms); await settle(); } };
}

test("a socket that answers stays open, even when a hidden tab runs its timers late", async (t) => {
  const { events, statuses, tick } = await setup(t);
  const [socket] = Socket.all;
  assert.equal(socket!.url, "ws://mint.test/ws?ticket=pass%261");
  socket!.open();
  socket!.onmessage!({ data: "not json" });
  socket!.onmessage!({ data: '{"type":"playback"}' });
  for (let i = 0; i < 12; i++) await tick(10_000);
  t.mock.timers.setTime(Date.now() + 60_000);
  await settle();
  assert.equal(Socket.all.length, 1);
  assert.deepEqual(statuses, ["connecting", "live"]);
  assert.deepEqual(events, [{ type: "playback" }]);
});

test("a dead socket is replaced when a ping goes unanswered, and sooner when the page wakes", async (t) => {
  const { live, tick } = await setup(t);
  Socket.all[0]!.open(); Socket.all[0]!.answers = false;
  await tick(10_000); await tick(7_999);
  assert.equal(Socket.all.length, 1);
  await tick(1);
  assert.equal(Socket.all.length, 2);
  assert.equal(Socket.all[0]!.readyState, 3);
  Socket.all[1]!.open(); Socket.all[1]!.answers = false;
  live.wake();
  await tick(4_000);
  assert.equal(Socket.all.length, 3);
});

test("the network returning replaces the socket at once, also one still connecting", async (t) => {
  const { live } = await setup(t);
  live.reconnect(); await settle();
  assert.equal(Socket.all.length, 2);
  Socket.all[1]!.open();
  live.reconnect(); await settle();
  assert.equal(Socket.all.length, 3);
});

test("failures back off, a hung connection is given up, and waking skips the wait", async (t) => {
  let pass: string | null = null, asked = 0;
  const { live, statuses, tick } = await setup(t, async () => { asked++; return pass; });
  assert.deepEqual([asked, statuses.at(-1)], [1, "offline"]);
  await tick(500); assert.equal(asked, 2);
  await tick(999); assert.equal(asked, 2);
  await tick(1); assert.equal(asked, 3);
  pass = "ok";
  live.wake(); await settle();
  assert.equal(Socket.all.length, 1);
  live.wake(); await settle();
  assert.equal(Socket.all.length, 1, "a connection in progress is left alone");
  await tick(20_000);
  assert.equal(statuses.at(-1), "offline");
  await tick(500);
  assert.equal(Socket.all.length, 2);
});

test("an ended session is reported, and resting or closing stays closed", async (t) => {
  const { live, ended, tick } = await setup(t);
  Socket.all[0]!.open();
  Socket.all[0]!.onclose!({ code: 4401 });
  assert.equal(ended(), 1);
  live.rest(); await tick(60_000);
  assert.equal(Socket.all.length, 1);
  live.wake(); await settle();
  assert.equal(Socket.all.length, 2);
  live.close(); live.wake(); await tick(60_000);
  assert.equal(Socket.all.length, 2);
});
