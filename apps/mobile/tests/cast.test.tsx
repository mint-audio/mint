import { createCast, type CastSource, type Native } from "../src/features/devices/cast";
import { createTransport } from "../src/features/player/engine";
import type { Client, Track } from "../src/types";

const song = (id: string) => ({ id, title: id, artist: "Ada", duration: 90000 }) as Track;
const tick = () => new Promise(resolve => setImmediate(resolve));

function room() {
  const calls: unknown[][] = [], loads: { token: number; url: string; position: number }[] = [], notices: string[] = [];
  let hear: (event: never) => void = () => {};
  const call = (name: string) => (...args: unknown[]) => { calls.push([name, ...args]); };
  const native = { addListener: (_: string, fn: typeof hear) => { hear = fn; return { remove() {} }; }, mintCastSearch() {}, mintCastConnect: call("connect"),
    mintCastDisconnect: call("disconnect"), mintCastLoad: (json: string) => loads.push(JSON.parse(json)), mintCastPlay: call("play"), mintCastPause: call("pause"),
    mintCastSeek: call("seek"), mintCastVolume: call("volume") } as unknown as Native;
  const cast = createCast(native);
  cast.search(true);
  const store = new Map<string, unknown>(), refused = new Set<string>();
  const client = { server: "https://mint.example", user: { id: "me" }, read: (key: string) => store.get(key), write: (key: string, value: unknown) => store.set(key, value),
    audio: async (track: Track) => ({ uri: track.id }), request: async () => ({}) } as unknown as Client;
  const phone: { uri: string; playing: boolean; released?: boolean; seek?: number }[] = [];
  const create = (source: { uri: string }) => {
    const player = { uri: source.uri, isLoaded: true, playing: false, paused: true, addListener: () => ({ remove() {} }), async seekTo(at: number) { this.seek = at; }, seek: 0,
      play() { this.playing = true; }, pause() { this.playing = false; }, setPlaybackRate() {}, setActiveForLockScreen() {}, clearLockScreenControls() {}, release() { this.released = true; }, released: false };
    phone.push(player);
    return player as never;
  };
  const engine = createTransport(client, text => notices.push(text), create, () => "event", undefined, true, undefined,
    () => cast.state.speaker ? async track => cast.create({ uri: track.id, type: "audio/flac", track, failed() { const again = refused.has(track.id); refused.add(track.id); return again; } } as CastSource) : undefined);
  cast.attach({ moved: engine.controls.moveOutput, volume: volume => engine.controls.configure({ volume }), press() {}, trouble: text => notices.push(text) });
  const say = (event: object) => hear(event as never);
  const status = (state: string, position = 0) => say({ kind: "status", token: loads[loads.length - 1].token, state, position, duration: 90 });
  return { cast, engine, calls, loads, notices, phone, store, say, status };
}

test("a speaker carries on where the phone was, plays the queue, and hands back", async () => {
  const { cast, engine, calls, loads, phone, store, say, status } = room();
  engine.controls.play([song("a"), song("b")]);
  await tick();
  engine.controls.seek(30);
  const joined = cast.connect("kitchen");
  say({ kind: "started", name: "Kitchen", volume: 0.25 });
  await joined; await tick();
  expect(phone[0].released).toBe(true);
  expect(loads[0]).toMatchObject({ url: "a", position: 30 });
  expect(engine.snapshot().volume).toBe(25);
  expect(calls).not.toContainEqual(expect.arrayContaining(["volume"]));
  status("playing", 31);
  expect(engine.snapshot().position).toBe(31);
  // A crash now must not leave the phone as quiet as the speaker.
  expect((store.get("player:https://mint.example:me") as { volume: number }).volume).toBe(100);
  engine.controls.toggle();
  expect(calls[calls.length - 1]).toEqual(["pause"]);
  status("paused", 32); engine.controls.toggle(); status("playing", 32);
  status("ended");
  await tick();
  expect(loads[1]).toMatchObject({ url: "b", position: 0 });
  status("playing", 5);
  cast.disconnect(true);
  say({ kind: "ended", failed: false });
  await tick();
  expect(engine.snapshot()).toMatchObject({ playing: true, position: 5, volume: 100 });
  expect(phone[1].uri).toBe("b");
  engine.dispose();
});

test("a speaker that is switched off doesn't start the phone, and one after another keeps playing", async () => {
  const { cast, engine, loads, say, status } = room();
  engine.controls.play([song("a")]);
  await tick();
  say({ kind: "started", name: "Kitchen", volume: 0.5 }); await tick(); status("playing", 10);
  const next = cast.connect("tv");
  say({ kind: "ended", failed: false });
  say({ kind: "started", name: "TV", volume: 0.1 });
  await next; await tick();
  expect(loads[1]).toMatchObject({ url: "a", position: 10 });
  status("playing", 11);
  say({ kind: "ended", failed: false });
  expect(engine.snapshot()).toMatchObject({ playing: false, position: 11, volume: 100 });
  engine.dispose();
});

test("a speaker that can't reach the server gives the music back and says why", async () => {
  const { engine, calls, loads, notices, phone, say, status } = room();
  engine.controls.play([song("a")]);
  await tick();
  say({ kind: "started", name: "Kitchen", volume: 0.5 }); await tick();
  status("failed"); await tick();
  expect(loads.length).toBe(2);
  status("failed");
  expect(calls[calls.length - 1]).toEqual(["disconnect"]);
  say({ kind: "ended", failed: false }); await tick();
  expect(notices).toHaveLength(1);
  expect(phone[1].playing).toBe(true);
  engine.dispose();
});
