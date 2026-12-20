import { setFeatures } from "@mint/client/features";
import { hostFor, hostSession, type HostSession } from "../src/features/host/session";
import { createTransport, type NativePlayer } from "../src/features/player/engine";
import { remote } from "../src/features/player/remote";
import type { Client, Track } from "../src/types";

jest.mock("expo-audio", () => ({}));
jest.mock("expo-speech", () => ({}));
jest.mock("../src/features/player/remote", () => ({ remote: { inJam: false } }));

const songs = (count: number): Track[] => Array.from({ length: count }, (_, i) => ({ id: `s${i}`, title: `Song ${i}`, artist: `Artist ${i}`, duration: 100_000 }));
const tick = async () => { for (let i = 0; i < 40; i++) await new Promise(resolve => setImmediate(resolve)); };
const people = ["nova", "rex"].map(id => ({ id, name: id, title: `DJ ${id}`, voice: { language: "en", rate: 1, pitch: 1 } }));

type Ask = { do: string; why?: string; text?: string; heard?: { what: string; song?: string }[]; songs?: string[]; before?: unknown; who?: string };
/** The real player engine, and a plugin that plays `library` in sets of five. Nothing here may need a timer. */
function setup(library: Track[], { offline = false, voice = false, answer = (_: Ask): unknown => undefined, stored = new Map<string, unknown>() } = {}) {
  let autoplay = 0, next = 0, sets = 0;
  const asked: Ask[] = [], spoken: string[] = [], now = { offline };
  const client = {
    server: "https://example.invalid", user: { id: "me", name: "Me", email: "" }, url: (path: string) => path,
    read: (key: string) => stored.get(key), write: (key: string, value: unknown) => stored.set(key, JSON.parse(JSON.stringify(value))),
    audio: async (track: Track) => ({ uri: track.id }), fetch: async (path: string) => { if (path.includes("mode=radio")) autoplay++; throw new Error("offline"); },
    prepareSpeech: (path: string) => { spoken.push(`prepare ${path}`); },
    speech: async (path: string) => { spoken.push(`say ${path}`); throw new Error("no sound here"); },
    request: async (path: string, _: string, body: Ask) => {
      if (now.offline) throw new Error("offline");
      if (path !== "/api/features/dj/host") return {};
      asked.push(body);
      const given = answer(body);
      if (given !== undefined) return given;
      if (body.do === "hello") return { people, chips: [] };
      if (body.do === "reserve") return { sets: [0, 1].map(i => ({ id: `kept${i}`, name: `Kept ${i}`, songs: body.songs!.slice(i * 2, i * 2 + 2), fits: i ? ["jazz"] : [], lines: [{ text: `No signal ${i}` }] })) };
      if (body.do !== "set" || !library.length) return { message: "Add some music." };
      const n = ++sets, chosen = Array.from({ length: 5 }, () => library[next++ % library.length]);
      return { set: { id: `set${n}`, name: `Set ${n}`, songs: chosen, say: `Line ${n}`, ...(voice && { sound: `say/${n}` }) } };
    },
  } as unknown as Client;
  let report: (status: object) => void = () => {};
  const audio = {
    isLoaded: true, playing: false, paused: false, duration: 100, volume: 1,
    addListener: (_: string, fn: typeof report) => { report = fn; return { remove() {} }; },
    seekTo: async () => {}, play() { audio.playing = true; }, pause() { audio.playing = false; }, replace() {},
    setPlaybackRate() {}, setActiveForLockScreen() {}, clearLockScreenControls() {}, release() { audio.playing = false; },
  };
  const engine = createTransport(client, () => {}, () => audio as never, () => "id"), downloads = library.slice(0, 4), liked = new Set<string>();
  const dj = hostSession(client, { feature: "dj", name: "DJ" });
  const observe = () => {
    const state = engine.snapshot();
    dj.listen({ player: { ...state, ...engine.controls, current: state.queue[state.index] } as unknown as NativePlayer, offline: now.offline, downloads, liked });
  };
  engine.subscribe(observe);
  observe();
  /** The player reports itself this far into the song. */
  const at = async (position: number) => {
    report({ isLoaded: true, isBuffering: true, playing: true, currentTime: 0, duration: 100 });
    report({ isLoaded: true, isBuffering: false, playing: true, currentTime: position, duration: 100 });
    await tick();
  };
  const finish = async () => {
    await at(99);
    report({ isLoaded: true, isBuffering: false, playing: false, currentTime: 100, duration: 100, didJustFinish: true });
    await tick();
  };
  return { engine, dj, client, stored, asked, spoken, at, finish, observe, offline: (on: boolean) => { now.offline = on; observe(); }, autoplayed: () => autoplay };
}

test("one tap keeps new sets coming until the listener plays something else", async () => {
  const { engine, dj, at, finish, autoplayed } = setup(songs(60));
  dj.open();
  await tick();
  expect(dj.snapshot().active).toBe(true);
  const heard = [engine.snapshot().queue[0].id];
  for (let i = 0; i < 14; i++) {
    await finish();
    const { queue, index } = engine.snapshot();
    heard.push(queue[index].id);
    expect(queue.length).toBeGreaterThan(index + 1);
  }
  expect(new Set(heard).size).toBe(15);
  expect(dj.snapshot().said).toBeGreaterThan(2);
  engine.controls.play([{ id: "mine", title: "Mine", artist: "Me" }]);
  await at(5);
  expect(dj.snapshot().active).toBe(false);
  // Only now may Autoplay go on.
  expect(autoplayed()).toBe(1);
  await finish();
  expect(engine.snapshot().queue).toHaveLength(1);
});

test("the server's voice is fetched while the music before it still plays", async () => {
  const { engine, dj, spoken, at, finish } = setup(songs(60), { voice: true });
  engine.controls.configure({ spoken: true });
  dj.open();
  await tick();
  await at(5);
  expect(spoken.slice(0, 2)).toEqual(["prepare /api/features/dj/call/say/1", "say /api/features/dj/call/say/1"]);
  for (let i = 0; i < 3; i++) await finish();
  expect(spoken.slice(2)).toEqual(["prepare /api/features/dj/call/say/2"]);
  while (dj.snapshot().said < 2) await finish();
  await at(1);
  expect(spoken[3]).toBe("say /api/features/dj/call/say/2");
  expect(dj.snapshot().line).toBe("Line 2");
});

test("two early skips change direction, and the plugin hears of them", async () => {
  const { engine, dj, asked, at } = setup(songs(60));
  dj.open();
  await tick();
  const first = engine.snapshot().queue.map(song => song.id), { said } = dj.snapshot();
  engine.controls.enqueue({ id: "mine", title: "Mine", artist: "Me" });
  for (let i = 0; i < 2; i++) { await at(5); engine.controls.next(); await tick(); }
  await at(1);
  expect(dj.snapshot().said).toBe(said + 1);
  expect(engine.snapshot().index).toBe(0);
  expect(first).not.toContain(engine.snapshot().queue[0].id);
  expect(engine.snapshot().queue.map(song => song.id)).toContain("mine");
  expect(asked.find(({ why }) => why === "shift")).toBeDefined();
  expect(asked.flatMap(({ heard }) => heard ?? []).filter(({ what }) => what === "left").map(({ song }) => song)).toEqual(first.slice(0, 2));
});

test("a song of their own in between doesn't end the DJ", async () => {
  const { engine, dj, at, finish } = setup(songs(60));
  dj.open();
  await tick();
  engine.controls.enqueue({ id: "mine", title: "Mine", artist: "Me" }, true);
  await finish();
  await at(5);
  expect(engine.snapshot().queue[engine.snapshot().index].id).toBe("mine");
  expect(dj.snapshot().active).toBe(true);
  await finish();
  expect(dj.snapshot().active).toBe(true);
});

test("without a connection it goes on with the sets this phone keeps, for hours", async () => {
  const { engine, dj, asked, finish, offline } = setup(songs(30));
  await dj.meet();
  await tick();
  expect(asked.map(ask => ask.do)).toEqual(["hello", "reserve"]);
  offline(true);
  await dj.ask("some jazz");
  await tick();
  expect([dj.snapshot().line, ...engine.snapshot().queue.slice(0, 2).map(({ id }) => id)]).toEqual(["No signal 1", "s2", "s3"]);
  await dj.ask("polka");
  expect(dj.snapshot().message).toMatch(/offline/);
  for (let i = 0; i < 25; i++) await finish();
  expect(dj.snapshot().active).toBe(true);
  expect(engine.snapshot().playing).toBe(true);
  expect(engine.snapshot().queue.every(song => ["s0", "s1", "s2", "s3"].includes(song.id))).toBe(true);
});

test("a request nothing matches says so and leaves the music alone", async () => {
  const { engine, dj } = setup(songs(60), { answer: ask => ask.do === "set" ? { message: "No matching songs. Try something else." } : undefined });
  await dj.ask("some jazz");
  expect(dj.snapshot()).toMatchObject({ busy: false, message: "No matching songs. Try something else." });
  expect(engine.snapshot().queue).toHaveLength(0);
});

test("a sleep timer that ends while music is still looked for keeps the night quiet", async () => {
  const { engine, dj } = setup([], { answer: ask => ask.do === "set" ? { soon: true, message: "Finding music for you." } : undefined });
  dj.open();
  await tick();
  expect(dj.snapshot()).toMatchObject({ active: true, message: "Finding music for you." });
  engine.controls.sleepUntil(Date.now() + 20);
  await new Promise(resolve => setTimeout(resolve, 40));
  expect(dj.snapshot().active).toBe(false);
});

test("in a Jam one set goes into everybody's queue", async () => {
  const { engine, dj, observe } = setup(songs(60));
  (remote as { inJam: boolean }).inJam = true;
  try {
    observe();
    dj.open();
    await tick();
    expect(engine.snapshot().queue).toHaveLength(0);
    await dj.ask();
    expect(engine.snapshot().queue).toHaveLength(5);
    expect(dj.snapshot().active).toBe(false);
  } finally { (remote as { inJam: boolean }).inJam = false; }
});

test("what the phone knew while the DJ was a part of Mint goes to the plugin, once", async () => {
  const memory = { version: 1, persona: "djx", kindScore: { mood: 2 }, recent: [], sessions: 3 };
  const { dj, client, asked } = setup(songs(9), { stored: new Map<string, unknown>([["djMemory", memory], ["djPersona", "rex"], ["djLine", "As I said"]]) });
  expect(dj.snapshot().line).toBe("As I said");
  await dj.meet();
  expect(dj.snapshot().person?.id).toBe("rex");
  expect(asked[0]).toMatchObject({ do: "hello", before: memory, who: "rex" });
  const again = hostSession(client, { feature: "dj", name: "DJ" });
  again.listen({ player: { queue: [], index: 0 } as unknown as NativePlayer, offline: false, downloads: [], liked: new Set() });
  await again.meet();
  expect(asked.filter(ask => ask.do === "hello").map(ask => !!ask.before)).toEqual([true, false]);
});

test("only a server with such a plugin has somebody", () => {
  const { client } = setup([]), said = { feature: "dj", name: "DJ", colors: ["#0b58b8", "#0bb38a"], card: null, voices: null };
  setFeatures({ features: [], host: said });
  const host = hostFor(client) as HostSession;
  expect(host).toBeDefined();
  setFeatures({ features: [{ id: "x", name: "X" }], host: said });
  expect(hostFor(client)).toBe(host);
  setFeatures({ features: [], host: null });
  expect(hostFor(client)).toBeUndefined();
});
