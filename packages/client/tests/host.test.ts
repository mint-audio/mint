import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import { createHost, type HostIo, type HostReport } from "../src/host.ts";

type Song = { id: string; title: string; duration: number };
const song = (id: string): Song => ({ id, title: id, duration: 100_000 });
const person = (id: string) => ({ id, name: id, title: `The ${id}`, voice: { language: "en", rate: 1, pitch: 1 } });
const tick = async () => { for (let i = 0; i < 30; i++) await new Promise(resolve => setImmediate(resolve)); };

// The clock only moves by hand, and timers never fire by themselves: behind a lock screen a phone holds them back.
beforeEach(() => { mock.timers.reset(); mock.timers.enable({ apis: ["setTimeout", "Date"], now: new Date(2026, 5, 1, 9) }); });
const wait = async (ms: number) => { mock.timers.tick(ms); await tick(); };
const later = (ms: number) => mock.timers.setTime(Date.now() + ms);

type Ask = Record<string, any>;
/** A player like the phone's, and a plugin that answers with `answer`. Nothing here may need a timer. */
function setup({ answer, offline = false, downloads = [] as Song[], stored = new Map<string, unknown>(), ...io }: Partial<HostIo<Song>> & { answer?: (ask: Ask) => unknown; offline?: boolean; downloads?: Song[]; stored?: Map<string, unknown> } = {}) {
  const asked: Ask[] = [], spoken: string[] = [], prepared: string[] = [], held: boolean[] = [];
  let queue: Song[] = [], index = 0, sets = 0;
  const report: HostReport<Song> = { coming: [], index: 0, time: 0, duration: 0, playing: false, failed: false, slept: false, offline, downloads, liked: new Set(), jam: false, spoken: true };
  const set = (songs = 4) => { const n = ++sets; return { set: { id: `set${n}`, name: `Set ${n}`, songs: Array.from({ length: songs }, (_, i) => song(`${n}-${i}`)), say: `Line ${n}`, sound: `say/${n}`, about: { kind: n } } }; };
  const host = createHost<Song>({
    name: "DJ",
    async ask(body) {
      asked.push(body);
      if (report.offline) throw new Error("offline");
      const given = await answer?.(body);
      if (given !== undefined) return given;
      return body.do === "hello" ? { people: [person("nova"), person("rex")], chips: [{ id: "calm", label: "Calm" }] } : body.do === "set" ? set() : {};
    },
    read: key => stored.get(key) as never, write: (key, value) => { stored.set(key, JSON.parse(JSON.stringify(value))); },
    play(songs) { queue = songs; index = 0; Object.assign(report, { time: 0, playing: true }); },
    enqueue(songs) { queue = [...queue, ...songs]; },
    speak: line => { spoken.push(line.sound ?? `own voice: ${line.text}`); }, prepare: line => { prepared.push(line.text); }, hold: on => { held.push(on); },
    ...io,
  });
  const tell = async (fields: Partial<HostReport<Song>> = {}) => {
    Object.assign(report, fields);
    host.observe({ ...report, current: queue[index], coming: queue.slice(index + 1), index, duration: queue[index]?.duration ?? 0 });
    await tick();
  };
  /** The song plays to its end; the screen stays off, so only the player speaks up. */
  const finish = async () => {
    await tell({ time: 1000, playing: true });
    later(98_000);
    await tell({ time: 99_000 });
    if (index < queue.length - 1) { index++; await tell({ time: 0 }); } else { index = 0; await tell({ time: 0, playing: false }); }
  };
  return { host, asked, spoken, prepared, held, stored, tell, finish, set, get queue() { return queue; }, get index() { return index; }, get playing() { return report.playing; },
    at: async (ms: number) => { later(ms); await tell({ time: ms, playing: true }); }, skip: async () => { index++; await tell({ time: 0 }); },
    add: (item: Song) => { queue = [...queue.slice(0, index + 1), item, ...queue.slice(index + 1)]; }, sets: () => asked.filter(ask => ask.do === "set") };
}

test("the music goes on for hours behind a lock screen, without a single timer", async () => {
  const it = setup();
  await it.tell();
  it.host.open();
  await tick();
  const heard = [it.queue[0]!.id];
  for (let i = 0; i < 150; i++) {
    await it.finish();
    assert.ok(it.queue.length > it.index + 1, "the next song is there before this one ends");
    heard.push(it.queue[it.index]!.id);
  }
  assert.equal(new Set(heard).size, 151);
  assert.deepEqual(it.spoken.slice(0, 3), ["say/1", "say/2", "say/3"]);
  // Fetched while the music before it still plays, and said once with each set.
  assert.deepEqual(it.prepared.slice(0, 2), ["Line 1", "Line 2"]);
  assert.equal(it.spoken.length, Math.ceil(151 / 4));
  assert.equal(it.sets()[0]!.why, "opening");
  assert.deepEqual([it.sets()[5]!.why, it.sets()[5]!.on.about], ["next", { kind: 5 }]);
  const out = it.asked.flatMap(ask => ask.heard ?? []).filter(event => event.what === "out");
  assert.ok(out.length > 145 && out.every(event => event.ms >= 85_000));
  assert.equal(it.held.at(-1), true);
});

test("two songs left early change the direction, and added songs stay", async () => {
  const it = setup();
  await it.tell();
  it.host.open();
  await tick();
  await it.at(5000);
  it.add(song("mine-now"));
  it.add(song("mine-later"));
  await it.skip(); await it.at(3000);
  await it.skip(); await it.at(3000);
  await it.skip(); await it.at(5000);
  assert.equal(it.sets().some(ask => ask.why === "shift"), false, "their own songs say nothing about the set");
  it.add(song("mine-last"));
  await it.skip(); await it.at(100);
  assert.equal(it.sets().some(ask => ask.why === "shift"), false, "nor does it cut theirs short");
  it.queue.push(song("mine-end"));
  await it.skip(); await it.at(100);
  const shift = it.sets().at(-1)!;
  assert.equal(shift.why, "shift");
  assert.equal(it.asked.flatMap(ask => ask.heard ?? []).filter(event => event.what === "left").length, 2);
  assert.deepEqual([it.index, it.queue.at(-1)!.id.startsWith("mine"), it.queue.some(({ id }) => id === "1-2")], [0, true, false]);
});

test("it ends when something else is played, and Autoplay may go on", async () => {
  const it = setup();
  await it.tell();
  it.host.open();
  await tick();
  await it.at(5000);
  it.queue.splice(0, 9, song("mine"));
  await it.at(5000);
  assert.equal(it.host.snapshot().active, false);
  assert.equal(it.held.at(-1), false);
});

test("a sleep timer keeps it quiet", async () => {
  const it = setup();
  await it.tell();
  it.host.open();
  await tick();
  for (let i = 0; i < 3; i++) await it.finish();
  const said = it.spoken.length;
  await it.tell({ time: 99_000 });
  await it.skip();
  // The next set began, but was stopped at once.
  assert.equal(it.spoken.length, said + 1);
  for (let i = 0; i < 3; i++) await it.finish();
  await it.tell({ slept: true, playing: false });
  later(60_000);
  await it.tell();
  assert.equal(it.spoken.length, said + 1);
});

test("an answer that comes after a newer wish is dropped", async () => {
  const held: ((value: unknown) => void)[] = [];
  const it = setup({ answer: ask => ask.do === "set" ? new Promise(resolve => held.push(resolve)) : undefined });
  await it.tell();
  void it.host.ask("jazz");
  await tick();
  void it.host.ask({ chip: "calm" });
  await tick();
  assert.deepEqual(it.sets().map(({ why, text, chip }) => [why, text ?? chip]), [["request", "jazz"], ["request", "calm"]]);
  held[1]!({ set: { id: "new", songs: [song("new")], say: "New" } });
  await tick();
  held[0]!({ set: { id: "old", songs: [song("old")], say: "Old" } });
  await tick();
  assert.deepEqual(it.queue.map(({ id }) => id), ["new"]);
  assert.deepEqual(it.spoken, ["own voice: New"]);
});

test("nothing that fits leaves the music alone, and songs on their way start it when they are here", async () => {
  let soon = 2;
  const it = setup({ answer: ask => ask.do !== "set" ? undefined : ask.why === "request" ? { message: "No matching songs." } : soon-- > 0 ? { soon: true, message: "Finding music for you." } : undefined });
  await it.tell();
  await it.host.ask("polka");
  assert.deepEqual([it.host.snapshot().message, it.host.snapshot().active, it.queue.length], ["No matching songs.", false, 0]);
  it.host.open();
  await tick();
  assert.deepEqual([it.host.snapshot().message, it.host.snapshot().active], ["Finding music for you.", true]);
  await wait(3100);
  await wait(3100);
  assert.deepEqual([it.host.snapshot().message, it.queue.length, it.spoken.length], ["", 4, 1]);
});

test("nothing more to play says so once", async () => {
  let sets = 0;
  const it = setup({ answer: ask => ask.do === "set" && sets++ ? {} : undefined });
  await it.tell();
  it.host.open();
  await tick();
  for (let i = 0; i < 4; i++) await it.finish();
  assert.deepEqual([it.host.snapshot().active, it.host.snapshot().message], [false, "The DJ ran out of music. Ask for something else."]);
});

const KEPT = { sets: [
  { id: "f1", name: "Favorites", songs: ["d0", "d1"], lines: [{ why: ["opening"], from: 5, to: 12, text: "Good morning." }, { why: ["request"], text: "You got it." }, { text: "Here you go." }], fits: ["favorites"], about: { kind: "favorites" } },
  { id: "n1", name: "Something new", songs: ["d2", "gone", "d3"], lines: [{ text: "New ones." }], fits: ["discovery", "something new"], about: { kind: "discovery" } },
] };
test("without a connection it goes on with the sets it kept, for hours, and tells the plugin later", async () => {
  const downloads = ["d0", "d1", "d2", "d3"].map(song);
  const it = setup({ downloads, answer: ask => ask.do === "reserve" ? KEPT : undefined });
  await it.tell();
  await it.host.meet();
  await tick();
  assert.deepEqual(it.asked.find(ask => ask.do === "reserve")!.songs, ["d0", "d1", "d2", "d3"]);
  await it.tell({ offline: true });
  await it.host.ask("some jazz");
  assert.match(it.host.snapshot().message, /offline/);
  it.host.open();
  await tick();
  assert.deepEqual([it.queue.map(({ id }) => id), it.host.snapshot().line], [["d0", "d1"], "Good morning."]);
  for (let i = 0; i < 40; i++) await it.finish();
  assert.ok(it.playing && it.host.snapshot().active);
  assert.ok(it.spoken.slice(1, 3).includes("own voice: New ones."));
  await it.host.ask("play something new please");
  assert.deepEqual(it.queue.slice(0, 2).map(({ id }) => id).sort(), ["d2", "d3"]);
  const before = it.asked.length;
  await it.tell({ offline: false });
  const told = it.asked.slice(before).find(ask => ask.do === "heard")!.heard;
  assert.ok(told.some((event: Ask) => event.what === "out" && event.about?.kind === "favorites"));
  assert.ok(told.some((event: Ask) => event.what === "begun" && event.songs));
  assert.deepEqual(it.stored.get("heard"), []);
});

test("a phone that kept nothing yet still plays its downloads, and a server that goes away is no end", async () => {
  let gone = false;
  const it = setup({ downloads: Array.from({ length: 9 }, (_, i) => song(`d${i}`)), answer: ask => { if (gone) throw new Error("gone"); return ask.do === "reserve" ? { sets: [] } : undefined; } });
  await it.tell();
  it.host.open();
  await tick();
  gone = true;
  for (let i = 0; i < 12; i++) await it.finish();
  assert.ok(it.playing && it.queue[it.index]!.id.startsWith("d"));
});

test("in a Jam one set goes into everybody's queue", async () => {
  const it = setup({ oneInJam: true });
  await it.tell({ jam: true });
  it.host.open();
  await tick();
  assert.equal(it.queue.length, 0);
  await it.host.ask();
  assert.deepEqual([it.queue.length, it.host.snapshot().active, it.spoken.length], [4, false, 1]);
});

test("a line that is being written: a phone waits for it a little, a browser starts the music and says it when it is there", async () => {
  const held: ((value: unknown) => void)[] = [];
  const answer = (ask: Ask) => ask.do === "line" ? new Promise(resolve => held.push(resolve)) : ask.do === "set" ? { set: { id: "w", songs: ["a", "b", "c", "d"].map(song), say: "Plain", writing: true } } : undefined;
  const phone = setup({ answer });
  await phone.tell();
  phone.host.open();
  await tick();
  assert.equal(phone.queue.length, 0);
  held.pop()!({ say: "Written", sound: "say/w" });
  await tick();
  assert.deepEqual([phone.queue.length, phone.spoken], [4, ["say/w"]]);

  const slow = setup({ answer });
  await slow.tell();
  slow.host.open();
  await tick();
  await wait(2600);
  assert.deepEqual(slow.spoken, ["own voice: Plain"]);

  held.length = 0;
  const browser = setup({ answer, early: true });
  await browser.tell();
  browser.host.open();
  await tick();
  assert.deepEqual([browser.queue.length, browser.spoken.length], [4, 0]);
  held[0]!({ say: "Written" });
  await tick();
  assert.deepEqual([browser.spoken, browser.host.snapshot().line], [["own voice: Written"], "Written"]);
  await browser.at(500);
  assert.equal(browser.sets().length, 2, "the next set is chosen at once");
});

test("what the device remembered goes over once, and the choice of who speaks stays here", async () => {
  const stored = new Map<string, unknown>(), big = { recent: Array.from({ length: 4000 }, (_, i) => `track-number-${i}`), keep: 1 };
  const it = setup({ stored, before: () => big });
  await it.tell();
  await it.host.meet();
  const hello = it.asked[0]!;
  assert.equal(hello.before.recent.at(-1), "track-number-3999");
  assert.ok(JSON.stringify(hello).length < 45_000);
  it.host.choose("rex");
  const again = setup({ stored, before: () => big });
  assert.equal(again.host.snapshot().person!.id, "rex", "known before the server answers");
  await again.tell();
  await again.host.meet();
  assert.deepEqual([again.asked[0]!.before, again.asked[0]!.who], [undefined, "rex"]);
});

test("strange answers don't get far", async () => {
  const it = setup({ answer: ask => ask.do === "hello" ? { people: [null, { id: 4 }, { id: "a", name: "A", voice: { rate: 99, own: 3 } }], chips: "x" }
    : ask.do === "set" ? { set: { id: "s", songs: [null, 3, song("ok")], say: 7, sound: "../../../secret" } } : undefined });
  await it.tell();
  it.host.open();
  await tick();
  assert.equal(it.host.snapshot().person!.voice.rate, 2);
  assert.deepEqual([it.queue.map(({ id }) => id), it.spoken, it.prepared], [["ok"], [], []]);
});
