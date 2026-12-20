import assert from "node:assert/strict";
import test from "node:test";
import { AUTO_LIMIT, downloadArtists, downloadLists, PhoneFull, Unavailable } from "../src/features/library/downloads.ts";

const settle = () => new Promise(resolve => setTimeout(resolve, 5));
const song = id => ({ id, title: id, artist: "Sol" });
const ready = (...ids) => ids.map(id => ({ id, track: song(id) }));

function phone(songs) {
  const records = new Map(), world = { songs, saved: [], asked: [], told: [], time: 0, gate: undefined, broken: new Set() };
  world.open = () => downloadLists({
    read: key => structuredClone(records.get(key)), write: (key, value) => records.set(key, structuredClone(value)),
    saved: () => world.saved, now: () => world.time, notify: text => world.told.push(text),
    songs: async list => { const all = world.songs[list.id ?? list.kind]; if (all instanceof Error) throw all; return all; },
    download: async track => {
      world.asked.push(track.id);
      await world.gate;
      if (world.broken.has(track.id)) throw world.broken.error ?? new Error("Audio unavailable.");
      world.saved = [track, ...world.saved];
    },
    size: async track => track.size ?? 1e6,
    remove: async track => { world.saved = world.saved.filter(item => item.id !== track.id); },
  });
  world.ids = () => world.saved.map(track => track.id).sort();
  return world;
}
const mix = { kind: "playlist", id: "mix", title: "Mix" }, other = { kind: "playlist", id: "other", title: "Other" };

test("one tap saves every song once, and songs added later follow", async () => {
  const world = phone({ mix: ready("a", "b", "a"), likes: ready("b") });
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(mix);
  await settle();
  assert.deepEqual(world.asked, ["a", "b"]);
  assert.deepEqual(lists.status(mix), { state: "saved", total: 2, saved: 2 });
  assert.deepEqual(world.told, ["“Mix” is ready offline."]);
  world.songs.mix = ready("a", "b", "c");
  lists.wake();
  await settle();
  assert.deepEqual(world.ids(), ["a", "b"]);
  world.time += 15 * 60000;
  lists.wake();
  await settle();
  assert.deepEqual(world.ids(), ["a", "b", "c"]);
  assert.equal(world.told.length, 1);
});

test("a restart or lost connection goes on where it stopped", async () => {
  const world = phone({ mix: ready("a", "b", "c") });
  const first = world.open();
  first.connection(true, false);
  let release;
  world.gate = new Promise(resolve => { release = resolve; });
  first.keep(mix);
  await settle();
  first.connection(false, false);
  release();
  await settle();
  assert.deepEqual(world.ids(), ["a"]);
  assert.deepEqual(first.status(mix), { state: "offline", total: 3, saved: 1 });
  first.stop();
  const second = world.open();
  second.connection(true, false);
  await settle();
  assert.deepEqual(world.asked, ["a", "b", "c"]);
  assert.equal(second.status(mix).state, "saved");
});

test("a restart soon after a full check doesn't read the lists again", async () => {
  const world = phone({ mix: ready("a"), auto: ready("b") });
  const restart = async () => { const lists = world.open(); lists.connection(true, false); await settle(); lists.stop(); return lists; };
  const first = world.open();
  first.connection(true, false);
  first.keep(mix);
  await first.setAuto(true);
  await settle();
  first.stop();
  world.songs = { mix: ready("a", "c"), auto: ready("b", "d") };
  await restart();
  assert.deepEqual(world.ids(), ["a", "b"]);
  const closed = world.open(); // The app was closed before it could look at what changed.
  closed.refresh(mix);
  closed.stop();
  await restart();
  assert.deepEqual(world.ids(), ["a", "b", "c"]);
  world.time = -1; // The clock was set back.
  await restart();
  assert.deepEqual(world.ids(), ["a", "b", "c", "d"]);
  world.broken.add("e");
  world.time = 15 * 60000;
  world.songs = { mix: ready("a", "e"), auto: ready("b", "e") };
  await restart();
  world.broken.clear();
  await restart();
  assert.equal(world.ids().includes("e"), true);
});

test("mobile data waits for Wi-Fi unless allowed, and only for that connection", async () => {
  const world = phone({ mix: ready("a"), other: ready("b") });
  const lists = world.open();
  lists.connection(true, true);
  lists.keep(mix);
  await settle();
  assert.deepEqual([world.asked, lists.status(mix).state, lists.needsWifi()], [[], "wifi", true]);
  lists.useMobileData();
  await settle();
  assert.deepEqual(world.ids(), ["a"]);
  lists.connection(true, false);
  lists.connection(true, true);
  lists.keep(other);
  await settle();
  assert.deepEqual(world.ids(), ["a"]);
  lists.connection(true, false);
  await settle();
  assert.deepEqual(world.ids(), ["a", "b"]);
});

test("failed and unfinished songs are tried again later, a full phone stops the list", async () => {
  const world = phone({ mix: [...ready("a", "b"), { id: "c" }] });
  world.broken.add("a");
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(mix);
  await settle();
  assert.deepEqual(lists.status(mix), { state: "partly", total: 3, saved: 1 });
  assert.match(world.told[0], /^1 song couldn't download/);
  world.broken.clear();
  world.songs.mix = ready("a", "b", "c");
  world.time += 5 * 60000;
  lists.wake();
  await settle();
  assert.equal(lists.status(mix).state, "saved");
  world.songs.other = ready("d", "e");
  world.broken = Object.assign(new Set(["d"]), { error: new PhoneFull() });
  lists.keep(other);
  await settle();
  assert.equal(world.asked.at(-1), "d");
  assert.match(world.told.at(-1), /almost full/);
});

test("removing a list keeps songs another list has; a song removed by hand stays away until asked for", async () => {
  const world = phone({ mix: ready("a", "b"), other: ready("b", "c") });
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(mix);
  lists.keep(other);
  await settle();
  await lists.drop(mix);
  assert.deepEqual(world.ids(), ["b", "c"]);
  assert.equal(lists.status(mix), undefined);
  lists.skip(song("c"));
  world.saved = world.saved.filter(track => track.id !== "c");
  lists.refresh(other);
  await settle();
  assert.deepEqual(world.ids(), ["b"]);
  lists.refresh({ ...other, title: "Renamed" });
  await settle();
  assert.equal(lists.lists()[0].title, "Renamed");
  assert.equal(lists.status(other).state, "saved");
  lists.keep(other);
  await settle();
  assert.deepEqual(world.ids(), ["b", "c"]);
});

test("removing a list while a song is on its way leaves nothing behind", async () => {
  const world = phone({ mix: ready("a", "b") });
  let release;
  world.gate = new Promise(resolve => { release = resolve; });
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(mix);
  await settle();
  await lists.drop(mix);
  release();
  await settle();
  assert.deepEqual([world.asked, world.ids()], [["a"], []]);
});

test("album songs are added to Mint first; ones that can't be had don't hold the album up", async () => {
  const album = { kind: "album", id: "record", title: "Record" };
  const world = phone({ record: [
    { videoId: "v1", add: async () => song("t1") },
    { videoId: "v2", add: async () => { throw new Unavailable(); } },
  ] });
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(album);
  await settle();
  assert.deepEqual(world.saved, [{ ...song("t1"), videoId: "v1" }]);
  assert.deepEqual(lists.status(album), { state: "saved", total: 1, saved: 1 });
  lists.keep(album);
  await settle();
  assert.deepEqual(world.asked, ["t1"]);
});

test("a deleted playlist is no longer kept, but its songs stay", async () => {
  const world = phone({ mix: ready("a") });
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(mix);
  await settle();
  world.songs.mix = Object.assign(new Error("Not found"), { status: 404 });
  lists.refresh(mix);
  await settle();
  assert.deepEqual([lists.lists(), world.ids()], [[], ["a"]]);
});

test("removing a list keeps songs that were saved by hand, and stops when the list is asked for again", async () => {
  const world = phone({ mix: ready("a", "b", "c") });
  world.saved = [song("a")];
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(mix);
  await settle();
  assert.deepEqual(world.ids(), ["a", "b", "c"]);
  const dropped = lists.drop(mix);
  lists.keep(mix);
  await dropped;
  await settle();
  assert.deepEqual([world.ids(), lists.status(mix).state], [["a", "b", "c"], "saved"]);
  await lists.drop(mix);
  assert.deepEqual(world.ids(), ["a"]);
});

test("artists with the most downloaded songs come first, with the first cover they have", () => {
  const by = (artist, thumb) => ({ ...song(artist), artist, thumb });
  assert.deepEqual(downloadArtists([by("Sol"), by("Ada"), by("", "x"), by("Sol", "cover"), by("Bo")]), [
    { name: "Sol", songs: 2, thumb: "cover" }, { name: "Ada", songs: 1, thumb: undefined }, { name: "Bo", songs: 1, thumb: undefined },
  ]);
});

test("Wi-Fi only can be turned off for good, and back on", async () => {
  const world = phone({ mix: ready("a"), other: ready("b") });
  const lists = world.open();
  lists.connection(true, true);
  lists.keep(mix);
  await settle();
  assert.deepEqual([lists.wifiOnly(), world.asked], [true, []]);
  lists.setWifiOnly(false);
  await settle();
  assert.deepEqual([lists.needsWifi(), world.ids()], [false, ["a"]]);
  lists.stop();
  const next = world.open();
  next.connection(true, true);
  next.keep(other);
  await settle();
  assert.deepEqual([next.wifiOnly(), world.ids()], [false, ["a", "b"]]);
  next.setWifiOnly(true);
  assert.equal(next.needsWifi(), true);
});

test("removing everything also stops the list and drops the song on its way", async () => {
  const world = phone({ mix: ready("a", "b") });
  let release;
  world.gate = new Promise(resolve => { release = resolve; });
  const lists = world.open();
  lists.connection(true, false);
  lists.keep(mix);
  await settle();
  lists.clear();
  world.saved = [];
  release();
  await settle();
  assert.deepEqual([lists.lists(), world.asked, world.ids()], [[], ["a"], []]);
});

const auto = { kind: "auto" }, big = (...ids) => ids.map(id => ({ id, track: { ...song(id), size: AUTO_LIMIT / 2 } }));

test("liked and recent songs stay within their space: new ones push out the last, without fetching it again", async () => {
  const world = phone({ auto: big("a", "b", "c") });
  world.saved = [song("hand")];
  const lists = world.open();
  lists.connection(true, false);
  await lists.setAuto(true);
  await settle();
  assert.deepEqual(world.ids(), ["a", "b", "hand"]);
  assert.deepEqual([lists.status(auto), lists.lists(), world.told], [{ state: "saved", total: 2, saved: 2 }, [], []]);
  world.songs.auto = big("new", "a", "b", "c");
  lists.refresh(auto);
  await settle();
  assert.deepEqual([world.ids(), world.asked], [["a", "hand", "new"], ["a", "b", "new"]]);
  lists.refresh(auto);
  await settle();
  assert.equal(world.asked.length, 3);
  // A song that can't be had must not cost another its place.
  world.songs.auto = big("broken", "new", "a");
  world.broken.add("broken");
  lists.refresh(auto);
  await settle();
  assert.deepEqual(world.ids(), ["a", "hand", "new"]);
  await lists.setAuto(false);
  assert.deepEqual([world.ids(), lists.status(auto)], [["hand"], undefined]);
});

test("automatic songs never use mobile data, and wait for lists the listener asks for", async () => {
  const world = phone({ auto: ready("a", "b"), mix: ready("b", "m") });
  const lists = world.open();
  lists.setWifiOnly(false);
  lists.connection(true, true);
  await lists.setAuto(true);
  await settle();
  assert.deepEqual([world.asked, lists.status(auto).state], [[], "wifi"]);
  let release;
  world.gate = new Promise(resolve => { release = resolve; });
  lists.connection(true, false);
  await settle();
  lists.keep(mix);
  release();
  await settle();
  assert.deepEqual(world.asked, ["a", "b", "m"]);
  assert.equal(lists.status(auto).state, "saved");
  // "b" belongs to the playlist too.
  await lists.setAuto(false);
  assert.deepEqual(world.ids(), ["b", "m"]);
});

test("a list that can't load removes nothing, and a song removed by hand stays away", async () => {
  const world = phone({ auto: ready("a", "b") });
  const lists = world.open();
  lists.connection(true, false);
  await lists.setAuto(true);
  await settle();
  world.songs.auto = new Error("Mint is down.");
  lists.refresh(auto);
  await settle();
  assert.deepEqual(world.ids(), ["a", "b"]);
  lists.skip(song("a"));
  world.saved = world.saved.filter(track => track.id !== "a");
  world.songs.auto = ready("a", "b");
  lists.refresh(auto);
  await settle();
  assert.deepEqual([world.ids(), lists.status(auto).total], [["b"], 1]);
  world.songs.auto = [];
  lists.refresh(auto);
  await settle();
  assert.deepEqual(world.ids(), []);
});
