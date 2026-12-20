import assert from "node:assert/strict";
import test from "node:test";
import { deviceLabel, deviceName, saveDeviceName } from "../src/lib/device-name";
import { startDeviceBridge } from "../src/lib/device-client";

const chrome = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";
const saved = new Map<string, string>();
Object.defineProperty(globalThis, "navigator", { configurable: true, value: { userAgent: chrome } });
Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
  getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => void saved.set(key, value), removeItem: (key: string) => void saved.delete(key),
} });

test("browsers are told apart by name and system", () => {
  assert.equal(deviceLabel(), "Chrome on Windows");
  assert.equal(deviceLabel(`${chrome} Edg/142.0`), "Edge on Windows");
  assert.equal(deviceLabel("Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X) AppleWebKit/605.1 CriOS/142.0 Mobile Safari/604.1"), "Chrome on iPad");
  assert.equal(deviceLabel("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15) AppleWebKit/605.1 Version/18.0 Safari/605.1"), "Safari on Mac");
  assert.equal(deviceLabel("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"), "Firefox on Linux");
  assert.equal(deviceLabel("something else"), "Browser");
});

test("a chosen name is kept until it is changed back", () => {
  saveDeviceName("Kitchen laptop");
  assert.equal(deviceName(), "Kitchen laptop");
  saveDeviceName("Chrome on Windows");
  assert.equal(deviceName(), "Chrome on Windows");
  assert.equal(saved.size, 0);
});

test("a rename from another device is remembered", async () => {
  saved.clear();
  const names = ["Old name", "Old name", "Kitchen laptop"];
  const bridge = startDeviceBridge({
    memberId: "member", storage: null, pollMs: 5, error: () => {}, execute: async () => {}, applyHandoff: async () => {},
    getState: () => ({ trackId: null, time: 0, duration: 0, playing: false, volume: 1, shuffle: false, repeat: 0, queue: [], currentIndex: 0 }) as never,
    fetcher: async (input) => String(input) === "/api/devices" ? Response.json({ id: "device", token: "t", name: "Old name" }, { status: 201 })
      : Response.json({ command: null, name: names.length > 1 ? names.shift() : names[0] }),
  });
  for (const end = Date.now() + 5000; deviceName() !== "Kitchen laptop" && Date.now() < end;) await new Promise((resolve) => setTimeout(resolve, 10));
  bridge.dispose();
  assert.equal(deviceName(), "Kitchen laptop");
});

test("a browser registers with its name and keeps it after the tab closes", async () => {
  saveDeviceName("Kitchen laptop");
  const registered: unknown[] = [];
  const open = async () => {
    const bridge = startDeviceBridge({
      memberId: "member", storage: null, pollMs: 5, error: () => {}, execute: async () => {}, applyHandoff: async () => {},
      getState: () => ({ trackId: null, time: 0, duration: 0, playing: false, volume: 1, shuffle: false, repeat: 0, queue: [], currentIndex: 0 }) as never,
      fetcher: async (input, init) => {
        if (String(input) !== "/api/devices") return Response.json({ command: null });
        const { name } = JSON.parse(String(init?.body));
        registered.push(name);
        return Response.json({ id: "device", token: "t", name }, { status: 201 });
      },
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    bridge.dispose();
  };
  await open(); await open();
  assert.deepEqual(registered, ["Kitchen laptop", "Kitchen laptop"]);
});

test("a Jam keeps its music where it is, and a new registration hears its commands again", async () => {
  const state = { trackId: null, time: 0, duration: 0, playing: false, volume: 1, shuffle: false, repeat: 0, queue: [], currentIndex: 0 };
  const song = "00000000-0000-4000-8000-000000000001", ids = ["00000000-0000-4000-8000-00000000000a", "00000000-0000-4000-8000-00000000000b"];
  const handoff = { queue: [song], currentIndex: 0, position: 0, playing: false, shuffle: false, repeat: 0 };
  // The second registration starts counting again.
  const commands = [{ sequence: 7, command: { action: "handoff", handoff } }, null, { sequence: 1, command: { action: "next" } }];
  const acks: { success: boolean; error?: string }[] = [], errors: string[] = [], done: string[] = [];
  let registered = 0;
  const bridge = startDeviceBridge({
    memberId: "member", storage: null, pollMs: 5, error: (text) => errors.push(text), inJam: () => true, getState: () => state as never,
    execute: async (command) => { done.push(command.action); }, applyHandoff: async () => { done.push("handoff"); },
    fetcher: async (input, init) => {
      const path = String(input);
      if (path === "/api/devices") return Response.json({ id: ids[registered++], token: "t" }, { status: 201 });
      if (path.endsWith("/ack")) { acks.push(JSON.parse(String(init?.body))); return Response.json({}); }
      if (!path.endsWith("/poll") || !commands.length) return Response.json({ command: null });
      const next = commands.shift();
      if (!next) return Response.json({ error: "Gone" }, { status: 404 });
      return Response.json({ command: { ...next, id: crypto.randomUUID(), deviceId: ids[registered - 1], expiresAt: new Date(Date.now() + 10_000).toISOString() } });
    },
  });
  for (const end = Date.now() + 5000; acks.length < 2 && Date.now() < end;) await new Promise((resolve) => setTimeout(resolve, 10));
  await assert.rejects(bridge.handoffTo(ids[0]!), /Leave the Jam/);
  bridge.dispose();
  assert.deepEqual(acks.map((ack) => ack.success), [false, true]);
  assert.match(acks[0]!.error!, /in a Jam/);
  assert.deepEqual(done, ["next"]);
  assert.deepEqual(errors, []);
});
