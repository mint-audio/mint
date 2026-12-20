import assert from "node:assert/strict";
import test from "node:test";
import { appPath, appPlaying, appTime, callPath, readAsked, readSet, readTold, songNow } from "../src/app-page";
import { askActions, djFeature, featurePlaces, featuresOf, isAppPage, mainPlaces, openActions, readOpen, readShelf } from "../src/features";

const song = "11111111-1111-4111-8111-111111111111";

test("a page only reaches paths of its own program", () => {
  for (const good of ["mixes", "mixes/a-1/sound/3.pack", "list?q=a%20b&n=2", "a.b/c~d"]) assert.equal(callPath(good), good);
  for (const bad of ["", "/mixes", "a/../b", "..", "a/./b", "a//b", "https://x.example/", "a%2f..%2fb", "a b", "a\\b", "a#b", "a?b#c", "x".repeat(700), 5, null]) assert.equal(callPath(bad), undefined, String(bad));
  assert.equal(readAsked("call", { path: "mixes", method: "PATCH" }), null);
  assert.deepEqual(readAsked("call", { path: "mixes", method: "GET", body: { a: 1 } }), { ask: "call", path: "mixes", method: "GET" });
  assert.deepEqual(readAsked("call", { path: "mixes", method: "POST" }), { ask: "call", path: "mixes", method: "POST", body: {} });
});

test("what Mint doesn't know is nothing", () => {
  for (const [name, what] of [["eval", "1"], ["constructor", {}], [undefined, null], ["picture", "https://x.example/a.png"], ["picture", "song:1"], ["words", "../x"], ["like", { id: "1", title: "A" }], ["toast", {}], ["copy", ""]] as const) assert.equal(readAsked(name, what), null, String(name));
  for (const [name, what] of [["go", { page: "../admin" }], ["go", { page: "mix", item: "a/b" }], ["open", { to: "admin" }], ["open", { to: "playlist", id: "1" }], ["open", { to: "album", id: "a/../b" }], ["menu", { song: { id: "x" } }], ["save", { path: "../secrets" }], ["keep", { name: "a b", value: "1" }],
    ["keep", { name: "a", value: "x".repeat(5000) }], ["key", { key: "F5" }], ["key", { key: "Enter" }], ["play", { song: {} }], ["add", { title: "A", songs: ["x"] }], ["__proto__", {}]] as const) assert.equal(readTold(name, what), null, `${name} ${JSON.stringify(what)}`);
  assert.deepEqual(readTold("key", { key: "m", code: "KeyM", extra: 1 }), { tell: "key", key: { key: "m", code: "KeyM", shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, repeat: false } });
  assert.deepEqual(readTold("wash", { colors: ["#ff0000", "url(x)", "#00ff00"] }), { tell: "wash", wash: null });
  assert.deepEqual(readTold("go", { page: "mix", item: "a1", replace: true }), { tell: "go", place: { page: "mix", item: "a1" }, replace: true });
});

test("sound a page plays is limited and knows whose turn it is", () => {
  const now = appPlaying({ id: "m1", title: "Evening", page: "mix", item: "m1", length: 100, at: 400, playing: true, volume: 9, loud: [0.5, 3, "x"], file: "../x", songs: [{ id: song, title: "A", artist: "B", at: 0, hue: 20, art: true }, { id: "x" }, { id: song, title: "C", at: 60 }], notes: [{ at: 5, text: "" }] })!;
  assert.deepEqual([now.at, now.volume, now.loud, now.file, now.songs?.length, now.notes], [100, 2, [0.5, 1], undefined, 2, []]);
  assert.equal(songNow(now.songs, 59)?.title, "A"); assert.equal(songNow(now.songs, 60)?.title, "C"); assert.equal(songNow([], 1), undefined);
  assert.equal(appTime({ ...now, at: 10 }, 5), 15); assert.equal(appTime({ ...now, at: 10, playing: false }, 5), 10); assert.equal(appTime({ ...now, at: 99 }, 5), 100);
  for (const bad of [null, {}, { id: "a", title: "A", page: "p" }, { id: "a", title: "A", page: "p", length: Infinity }]) assert.equal(appPlaying(bad), null);
  assert.deepEqual(readSet({ title: "DJ", songs: [{ title: "A", artist: 4 }, {}] }), { title: "DJ", songs: [{ title: "A", artist: "" }] });
  assert.equal(readSet(null), null);
});

test("pages with code stand where the plugin says, and links to Mix go on working", () => {
  const all = featuresOf({ features: [{ id: "mix", name: "Mix", icon: "disc", dj: true, shelf: true, library: true, pages: [{ id: "mix", name: "Mix", menu: true, main: true, app: true }, { id: "about", name: "About", menu: true, main: true }],
    actions: [{ id: "mix", name: "Mix it", on: ["playlist", "queue"], opens: "mix" }, { id: "note", name: "Note", on: ["song", "playlist"] }] }] });
  assert.deepEqual(mainPlaces(all).map(({ name }) => name), ["Mix"]);
  assert.deepEqual(featurePlaces(all).map(({ page }) => page.id), ["about"], "only a page of its own can be a main place");
  assert.ok(isAppPage(all[0], "mix") && !isAppPage(all[0], "about") && djFeature(all)?.id === "mix" && !djFeature([]));
  assert.deepEqual(openActions(all, "playlist").map(({ action }) => action.id), ["mix"]);
  assert.deepEqual([askActions(all, "playlist"), askActions(all, "song").map(({ action }) => action.id)], [[], ["note"]]);
  assert.equal(appPath("mix", { page: "mix", item: "a" }), "/app/mix/a"); assert.equal(appPath("garden", { page: "map" }), "/app/plugin/garden/map");
});

test("where pages are comes only from the plugin's own addresses", () => {
  const good = { pages: { mix: "index.html", bad: "../x", "A B": "x.html" }, files: "/api/features/mix/app/k1/", media: "/api/features/mix/open/t1/", seconds: 7200 };
  assert.deepEqual(readOpen("mix", good), { ...good, pages: { mix: "index.html" } });
  for (const bad of [{ ...good, files: "/api/features/other/app/k1/" }, { ...good, media: "https://x.example/" }, { ...good, files: "/api/features/mix/app/../../x/" }, null]) assert.equal(readOpen("mix", bad), null);
  assert.equal(readShelf({ title: "Mixes", cards: [{ id: "x" }] }), null);
  assert.deepEqual(readShelf({ title: "Mixes", cards: [{ id: "x", title: "Evening", page: "mix", item: "x", songs: [song, "y"], colors: ["#000000", "red"] }] })?.cards[0]?.songs, [song]);
});
