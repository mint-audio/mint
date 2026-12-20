import React from "react";
import { AppState } from "react-native";
import { act, fireEvent, render, screen } from "@testing-library/react-native";
import { JamContext, SocialProvider, useSocialPlayer, type Session } from "../src/features/social/jam";
import { ImportProvider, useImportStore } from "../src/features/catalog/imports";
import { createTransport, type NativePlayer } from "../src/features/player/engine";
import type { Client, Player } from "../src/types";
import { LiveContext } from "../src/navigation/live";
import { JamSheet } from "../src/features/social/JamSheet";
import { JamReactions } from "../src/features/social/JamReactions";

const skips: ((command: string) => void)[] = [];
jest.mock("expo-audio", () => ({}));
jest.mock("expo-speech", () => ({}));
jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Ionicons" }));
jest.mock("expo-image", () => ({ Image: "Image" }));
jest.mock("expo-linear-gradient", () => ({ LinearGradient: "Gradient" }));
jest.mock("react-native-safe-area-context", () => require("react-native-safe-area-context/jest/mock").default);
jest.mock("../src/features/player/remote", () => ({ remote: { onSkip: (fn: () => void) => { mockSkips().push(fn); return () => {}; } } }));
const mockSkips = () => skips;
const wakes = new Set<(state: string) => void>();

const song = (entryId: number) => ({ entryId, trackId: `t${entryId}`, title: `Song ${entryId}`, artist: "Test", artworkUrl: null,
  durationSec: 100, addedBy: { userId: "me", name: "Me" } });

/** A small Jam server and a phone whose timers never fire, as behind Android's lock screen. */
function setup() {
  jest.useFakeTimers({ doNotFake: ["nextTick", "setImmediate", "queueMicrotask"] });
  jest.setSystemTime(1_000_000);
  Object.defineProperty(AppState, "currentState", { configurable: true, get: () => "background" });
  jest.spyOn(AppState, "addEventListener").mockImplementation((_, fn) => { wakes.add(fn as () => void); return { remove: () => wakes.delete(fn as () => void) } as never; });
  const server = { order: [1, 2, 3], entryId: 1, revision: 1, updatedAtMs: Date.now(), positionMs: 0, playing: true, gone: false, host: true, started: true, fail: "", extra: {} };
  const asked: string[] = [];
  const sent: { action?: string; op?: string; trackIds?: string[] }[] = [];
  const polls: (() => void)[] = [];
  const view = () => ({ id: "j", code: "ABCD", name: "Jam", isHost: server.host, hostId: "me", settings: { guestsCanAdd: true, guestsCanControl: false },
    members: [{ userId: "me", name: "Me" }], queue: server.order.map(song), serverNowMs: Date.now(), revision: server.revision,
    playback: { entryId: server.entryId, playing: server.playing, positionMs: server.positionMs, updatedAtMs: server.updatedAtMs }, ...server.extra });
  const client = {
    server: "https://example.invalid", user: { id: "me", name: "Me", email: "" }, url: (path: string) => path,
    read: () => undefined, write: () => {}, audio: async (track: { id: string }) => ({ uri: track.id }),
    request: async (path: string, method = "GET", body?: { action?: string; op?: string; entryId?: number; positionMs?: number }) => {
      if (path === "/api/jams/current") return { jam: server.started ? view() : null };
      if (path === "/api/jams") { Object.assign(server, { started: true, order: [], playing: false }); return view(); }
      if (method === "GET" && path.startsWith("/api/jams/")) {
        asked.push(path);
        if (Number(/since=(\d+)/.exec(path)![1]) === server.revision && !server.gone) await new Promise<void>(resolve => polls.push(resolve));
        if (server.gone) throw Object.assign(new Error("gone"), { status: 410 });
        return view();
      }
      if (!path.startsWith("/api/jams/")) return {};
      sent.push(body!);
      if (body && "deviceId" in body) server.extra = { members: [{ userId: "me", name: "Me", audioDevice: body.deviceId ? { id: body.deviceId, name: "" } : null }] };
      if (server.fail === body!.op) throw new Error("offline");
      server.revision++;
      if (body!.action === "next" || body!.action === "ended") {
        server.entryId = server.order[server.order.indexOf(server.entryId) + 1];
        Object.assign(server, { updatedAtMs: Date.now(), positionMs: 0 });
      }
      if (body!.op === "clear") server.order = server.order.slice(0, server.order.indexOf(server.entryId) + 1);
      if (body!.op === "replace") Object.assign(server, { order: (body as { trackIds: string[] }).trackIds.map((_, i) => i + 1), entryId: 1, playing: true });
      if (body!.action === "seek") Object.assign(server, { positionMs: body!.positionMs, updatedAtMs: Date.now() });
      if (body!.action === "pause") server.playing = false;
      return view();
    },
  } as unknown as Client;
  let report: (status: object) => void = () => {};
  const audio = {
    isLoaded: true, playing: false, paused: false, duration: 100, source: undefined as unknown, volume: 1,
    addListener: (_: string, fn: typeof report) => { report = fn; return { remove() {} }; },
    seekTo: async () => {}, play() { audio.playing = true; }, pause() { audio.playing = false; }, replace(source: unknown) { audio.source = source; },
    setPlaybackRate() {}, setActiveForLockScreen() {}, clearLockScreenControls() {}, release() { audio.playing = false; },
    fail() { report({ isLoaded: false, playbackState: "failed", currentTime: 0, playing: false, duration: 100 }); },
  };
  const engine = createTransport(client, () => {}, source => { audio.source = source; return audio as never; }, () => "id");
  const notify = jest.fn();
  let shown: NativePlayer, session: Session;
  function Screen({ player }: { player: Player }) { shown = useSocialPlayer(player as NativePlayer); session = React.useContext(JamContext)!; return null; }
  function Phone({ offline = false, children }: { offline?: boolean; children?: React.ReactNode }) {
    const state = React.useSyncExternalStore(engine.subscribe, engine.snapshot);
    const player = { ...state, ...engine.controls, current: state.queue[state.index] };
    return <SocialProvider client={client} player={player} offline={offline} notify={notify}><Screen player={player} />
      {children && <ImportProvider client={client} player={player} notify={notify}>{children}</ImportProvider>}</SocialProvider>;
  }
  const play = (position: number, didJustFinish = false) => act(async () => {
    report({ isLoaded: true, currentTime: position, playing: audio.playing, duration: 100, didJustFinish });
  });
  return { server, sent, asked, polls, audio, engine, notify, play, Phone, shown: () => shown, session: () => session };
}
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); wakes.clear(); skips.length = 0; });

test("a locked phone plays from one Jam song into the next, follows the host's lock screen, and stops with the Jam", async () => {
  const { server, sent, polls, audio, engine, notify, play, Phone } = setup();
  render(<Phone />);
  await act(async () => {});
  expect(audio.source).toEqual({ uri: "t1" });
  expect(engine.snapshot().queue.length).toBe(3);
  jest.setSystemTime(1_099_600);
  await play(99.6);
  jest.setSystemTime(1_100_000);
  await play(100, true);
  expect(audio.source).toEqual({ uri: "t2" });
  expect(audio.playing).toBe(true);
  expect(sent).toEqual([{ action: "ended", entryId: 1 }]);
  expect(server.entryId).toBe(2);
  // Nothing waits for a timer: the next question goes out when the player reports.
  const asked = polls.length;
  polls.forEach(answer => answer());
  await act(async () => {});
  jest.setSystemTime(1_100_500);
  await play(0.5);
  expect(polls.length).toBeGreaterThan(asked);
  await act(async () => skips.at(-1)!("next"));
  expect(sent.at(-1)).toEqual({ action: "next" });
  expect(audio.source).toEqual({ uri: "t3" });
  server.gone = true;
  polls.splice(0).forEach(answer => answer());
  await act(async () => {});
  expect(audio.playing).toBe(false);
  expect(engine.snapshot().queue).toEqual([]);
  expect(notify).toHaveBeenCalledWith("This Jam ended or you’re no longer a member.");
});

test("quick changes to the queue all arrive, and clearing is one request", async () => {
  const { sent, Phone, shown, server } = setup();
  render(<Phone />);
  await act(async () => {});
  await act(async () => {
    const track = { id: "new", title: "New", artist: "Test" };
    shown().enqueue(track);
    shown().enqueue(track, true);
    shown().clearUpcoming!();
  });
  expect(sent.map(body => body.op)).toEqual(["add", "add", "clear"]);
  expect(server.order).toEqual([1]);
});

test("playing a list during a Jam brings all of it to everyone; a guest adds it, or just the song they tap", async () => {
  const { sent, server, notify, Phone, shown, polls } = setup();
  render(<Phone />);
  await act(async () => {});
  const tracks = ["a", "b", "c"].map(id => ({ id, title: id, artist: "Test" }));
  await act(async () => shown().play(tracks));
  await act(async () => shown().play(tracks, 1));
  expect(sent.splice(0)).toEqual([
    { op: "replace", trackIds: ["a", "b", "c"], startIndex: 0 }, { op: "replace", trackIds: ["b", "c"], startIndex: 0 }]);
  server.host = false;
  server.revision++;
  polls.splice(0).forEach(answer => answer());
  await act(async () => {});
  await act(async () => shown().play(tracks));
  await act(async () => shown().play(tracks, 1));
  expect(sent).toEqual([
    { op: "add", trackIds: ["a", "b", "c"], playNext: false }, { op: "add", trackIds: ["b"], playNext: false }]);
  expect(notify).toHaveBeenLastCalledWith("Added to the Jam.");
});

test("a list played for the Jam is heard here too, also after this phone was paused", async () => {
  const { engine, audio, Phone, shown, session } = setup();
  render(<Phone />);
  await act(async () => {});
  await act(async () => engine.controls.toggle());
  expect(session().held).toBe(true);
  expect(audio.playing).toBe(false);
  await act(async () => shown().play([{ id: "a", title: "a", artist: "Test" }]));
  expect(session().held).toBe(false);
  expect(audio.playing).toBe(true);
});

test("a phone that just adds songs stays quiet, still shows the song, and can start listening later", async () => {
  const { sent, audio, engine, Phone, shown, session } = setup();
  render(<Phone />);
  await act(async () => {});
  expect(audio.playing).toBe(true);
  await act(async () => session().listenHere("j", false));
  expect(audio.playing).toBe(false);
  expect(engine.snapshot().queue).toEqual([]);
  jest.setSystemTime(1_040_000);
  await act(async () => session().retry());
  expect(audio.playing).toBe(false);
  expect(shown()).toMatchObject({ playing: true, index: 0, position: 40, duration: 100 });
  // The buttons still work for everyone.
  await act(async () => shown().next());
  expect(sent.at(-1)).toEqual({ action: "next" });
  expect(audio.playing).toBe(false);
  await act(async () => session().listenHere("j", true));
  expect(audio.source).toEqual({ uri: "t2" });
  expect(audio.playing).toBe(true);
});

test("one device of each member plays the Jam: the phone makes way for a laptop, and takes over when asked", async () => {
  const { server, sent, polls, audio, engine, play, Phone, session } = setup();
  const device = (audioDevice: object | null) => {
    server.revision++;
    server.extra = { members: [{ userId: "me", name: "Me", audioDevice }] };
  };
  device(null);
  render(<Phone />);
  await act(async () => {});
  await play(3);
  expect(audio.playing).toBe(true);
  device({ id: "laptop", name: "Laptop" });
  polls.splice(0).forEach(answer => answer());
  await act(async () => {});
  expect(audio.playing).toBe(false);
  expect(session()).toMatchObject({ silent: true, elsewhere: "Laptop" });
  // What the server still says about the laptop doesn't undo the choice made here.
  await act(async () => session().listenHere("j", true));
  expect(audio.playing).toBe(true);
  const claim = sent.at(-1) as { deviceId: string };
  expect(claim.deviceId).toBeTruthy();
  device({ id: claim.deviceId, name: "Phone" });
  await act(async () => session().retry());
  expect(audio.playing).toBe(true);
  expect(session()).toMatchObject({ silent: false, elsewhere: undefined });
  await act(async () => session().listenHere("j", false));
  expect(sent.at(-1)).toEqual({ deviceId: "", name: "" });
});

test("a Jam heard on a laptop leaves the phone's own songs alone", async () => {
  const { server, engine, polls, Phone, session } = setup();
  server.started = false;
  render(<Phone />);
  await act(async () => {});
  await act(async () => engine.controls.play([{ id: "own", title: "Own", artist: "Test" }]));
  server.started = true;
  server.extra = { members: [{ userId: "me", name: "Me", audioDevice: { id: "laptop", name: "Laptop" } }] };
  await act(async () => session().retry());
  expect(session().silent).toBe(true);
  expect(engine.snapshot()).toMatchObject({ playing: false, queue: [{ id: "own" }] });
});

test("songs found during a Jam go to the Jam, not to this phone's own player", async () => {
  const { sent, engine, Phone } = setup();
  const own = jest.spyOn(engine.controls, "play");
  let store: ReturnType<typeof useImportStore>;
  function Found() { store = useImportStore(); return null; }
  render(<Phone><Found /></Phone>);
  await act(async () => {});
  // What the store calls once a song is ready.
  const { deps } = store! as unknown as { deps: { play(items: object[]): void; append(items: object[]): void } };
  await act(async () => { deps.play([{ id: "a" }]); deps.append([{ id: "b" }, { id: "c" }]); });
  expect(sent).toEqual([
    { op: "replace", trackIds: ["a"], startIndex: 0 }, { op: "add", trackIds: ["b", "c"], playNext: false }]);
  expect(own).not.toHaveBeenCalled();
});

test("songs a guest was waiting for stay out of a Jam they join, and out of their own queue once it ends", async () => {
  for (const host of [true, false]) {
    const { server, polls, Phone } = setup();
    server.host = host;
    let store: ReturnType<typeof useImportStore>;
    function Found() { store = useImportStore(); return null; }
    const phone = render(<Phone><Found /></Phone>);
    const stop = jest.spyOn(store!, "stop");
    await act(async () => {});
    expect(stop).toHaveBeenCalledTimes(host ? 0 : 1);
    server.gone = true;
    await act(async () => { while (polls.length) polls.shift()!(); });
    expect(stop).toHaveBeenCalledTimes(host ? 1 : 2);
    phone.unmount();
  }
});

test("a locked phone plays on through a short gap in the connection; in hand it leaves the Jam's music", async () => {
  const { audio, engine, play, Phone } = setup();
  const phone = render(<Phone />);
  await act(async () => {});
  await play(10);
  phone.rerender(<Phone offline />);
  await act(async () => {});
  expect(audio.playing).toBe(true);
  phone.rerender(<Phone />);
  await act(async () => {});
  expect(audio.playing).toBe(true);
  expect(engine.snapshot().queue.length).toBe(3);
  phone.rerender(<Phone offline />);
  Object.defineProperty(AppState, "currentState", { configurable: true, get: () => "active" });
  await act(async () => wakes.forEach(wake => wake("active")));
  expect(audio.playing).toBe(false);
});

test("a song that couldn't play offers Play, which tries again", async () => {
  const { sent, audio, play, Phone, shown } = setup();
  render(<Phone />);
  await act(async () => {});
  await play(10);
  // The player tries once more by itself, then waits: skipping is up to the Jam.
  await act(async () => audio.fail());
  expect(audio.source).toEqual({ uri: "t1" });
  expect(shown().playing).toBe(true);
  await act(async () => audio.fail());
  expect(audio.source).toEqual({ uri: "t1" });
  expect(shown().playing).toBe(false);
  await act(async () => shown().toggle());
  expect(audio.playing).toBe(true);
  expect(shown().playing).toBe(true);
  expect(sent).toEqual([]);
});

test("starting a Jam from the player keeps the song going and shows the invite", async () => {
  const { server, sent, audio, engine, play, Phone } = setup();
  server.started = false;
  const go = jest.fn(), close = jest.fn();
  function Player() {
    // The Jam itself doesn't redraw as the song plays.
    React.useSyncExternalStore(engine.subscribe, engine.snapshot);
    const value = { player: React.useContext(JamContext)!.player, offline: false, client: { server: "https://example.invalid" } };
    return <LiveContext.Provider value={value as never}><JamSheet go={go} close={close} /></LiveContext.Provider>;
  }
  render(<Phone><Player /></Phone>);
  await act(async () => {});
  await act(async () => engine.controls.play([{ id: "t1", title: "Song 1", artist: "Test" }, { id: "t2", title: "Song 2", artist: "Test" }]));
  await play(42);
  expect(screen.queryByLabelText(/QR code/)).toBeNull();
  await act(async () => fireEvent.press(screen.getByRole("button", { name: "Start a Jam" })));
  expect(sent).toEqual([{ op: "replace", trackIds: ["t1", "t2"], startIndex: 0 }, { action: "seek", positionMs: 42000 }]);
  expect(audio.playing).toBe(true);
  expect(engine.snapshot().position).toBe(42);
  expect(screen.getByLabelText("QR code that opens the invite for Jam")).toBeTruthy();
  expect(screen.getByText("Me listening")).toBeTruthy();
  fireEvent.press(screen.getByRole("button", { name: "Open Jam" }));
  expect(go).toHaveBeenCalledWith({ kind: "social", title: "Jams & Blends" });
});

test("a Jam still starts when its songs couldn't be carried over", async () => {
  const { server, notify, play, engine, Phone, session } = setup();
  Object.assign(server, { started: false, fail: "replace" });
  render(<Phone />);
  await act(async () => {});
  await act(async () => engine.controls.play([{ id: "t1", title: "Song 1", artist: "Test" }]));
  await play(5);
  await act(async () => { await session().start({ ...engine.snapshot(), ...engine.controls, current: engine.snapshot().queue[0] }); });
  expect(session().jam?.id).toBe("j");
  expect(notify).toHaveBeenCalledWith("Your songs couldn’t be carried into the Jam.");
});

test("a reaction floats on every phone in the Jam: at once on the one that sent it, and once on the others", async () => {
  const { server, sent, asked, polls, Phone } = setup();
  Object.defineProperty(AppState, "currentState", { configurable: true, get: () => "active" });
  server.extra = { reactions: ["🔥", "👏"], members: [{ userId: "me", name: "Me" }, { userId: "bo", name: "Bo" }] };
  const phone = render(<Phone><JamReactions open buttons /></Phone>);
  await act(async () => {});
  expect(asked.at(-1)).toBe("/api/jams/j?since=1&wait=1&seen=1000000");
  await act(async () => fireEvent.press(screen.getByRole("button", { name: "React with 🔥" })));
  const mine = sent.at(-1) as { emoji: string; from: string };
  expect(mine.emoji).toBe("🔥");
  const shown = (emoji: string) => screen.queryAllByText(emoji, { includeHiddenElements: true }).length;
  expect([shown("🔥"), shown("👏")]).toEqual([2, 1]);
  Object.assign(server.extra, { reacted: [{ id: 1_000_001, ...mine }, { id: 1_000_002, emoji: "👏", from: "tv" }] });
  polls.splice(0).forEach(answer => answer());
  await act(async () => {});
  expect([shown("🔥"), shown("👏")]).toEqual([2, 2]);
  // Alone there is nobody to react to.
  Object.assign(server, { revision: 9, extra: { reactions: ["🔥"] } });
  await act(async () => { jest.advanceTimersByTime(300); });
  polls.splice(0).forEach(answer => answer());
  await act(async () => {});
  expect(asked.at(-1)).toContain("&seen=1000002");
  expect(screen.queryByRole("button", { name: /React with/ })).toBeNull();
  phone.unmount();
});
