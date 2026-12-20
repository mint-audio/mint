import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { FEATURE_ICONS, featureIcon } from "../src/feature-icons";
import { fieldStart, fieldTrouble, writtenValues, liveValue, readBlocks, readField, readPanel, readReply, readScreen, readTap, savedIds, screenHead, screenWash } from "../src/feature-ui";
import { canAct, currentFeatures, currentVoice, featureActions, featureHomePath, featureLook, featurePanels, featurePlaces, featureScreenPath, featuresLive, featuresOf, featuresSeen, newsAbout, onFeatureNews, onFeatures, readFeatureNews, readFeatureServer,
  readFeatureSettings, readHomeCards, readNotices, savedOfAlbum, setFeatures, splitPlaces, tellFeatures, unseenNotices, voiceOf } from "../src/features";
import { appLink, linkTarget, pluginPath } from "../src/links";
import { pixelPath } from "../src/pixels";
import { THEMES } from "../src/theme";

const file = (name: string) => new URL(`./fixtures/${name}`, import.meta.url);
const sample = () => JSON.parse(readFileSync(file("feature-screen.sample.json"), "utf8"));
const KINDS = ["hero", "tabs", "scene", "stats", "songs", "progress", "progress", "bars", "heading", "cards", "rows", "notice", "form", "buttons", "text", "empty", "text"];
const garden = { id: "showcase", name: "Song Garden", icon: "flower", colors: ["#1f8f5f", "#e8a93a"], on: true, home: true, notices: true, unseen: 2, panel: { name: "Plant", icon: "sprout" },
  pages: [{ id: "garden", name: "Garden", icon: "flower", menu: true, admin: false }, { id: "plant", name: "Plant" }, { id: "manage", name: "Look after the gardens", menu: true, admin: true }],
  actions: [{ id: "plant", name: "Plant in my garden", icon: "sprout", on: ["song"] }, { id: "best", name: "Plant this album", on: ["album", "moon"] }] };

test("the sample page reads whole, in its order", () => {
  const screen = readScreen(sample())!;
  assert.deepEqual(screen.blocks.map(({ kind }) => kind), KINDS);
  assert.equal(screen.newer, undefined);
  assert.equal(screen.more[0]!.label, "Copy a link");
  const songs = screen.blocks.find((block) => block.kind === "songs")!;
  assert.deepEqual(songs.kind === "songs" && songs.songs.map(({ track, found, note }) => [track?.title ?? found?.title, note]), [["Clair de Lune", "Bud"], ["Rain on Leaves", undefined]]);
  assert.deepEqual(songs.kind === "songs" && savedIds(songs.songs), ["11111111-1111-4111-8111-111111111111"]);
  assert.match(screenWash(screen, ["#000000", "#ffffff"]).picture!, /bed/);
});

// The server writes the same sample after its own checks, so that both sides agree.
test("the server's checked sample reads the same", { skip: !existsSync(file("feature-screen.checked.json")) }, () => {
  const screen = readScreen(JSON.parse(readFileSync(file("feature-screen.checked.json"), "utf8")))!;
  assert.deepEqual(screen.blocks.map(({ kind }) => kind), KINDS);
  const ours = readScreen(sample())!;
  assert.equal(screen.title, ours.title);
  assert.ok(screen.tint);
  for (const [at, block] of screen.blocks.entries()) assert.deepEqual(Object.keys(block).sort(), Object.keys(ours.blocks[at]!).sort(), block.kind);
});

test("what a newer plugin knows and this Mint doesn't is left out", () => {
  const screen = readScreen({ title: "New", holo: 1, blocks: [{ kind: "hologram", alt: "Words instead" }, { kind: "nonsense" }, { kind: "text", text: "Here", shine: true },
    { kind: "buttons", buttons: [{ label: "Bad", tap: { web: "javascript:alert(1)" } }, { label: "Fly", tap: { fly: 1 } }] },
    { kind: "rows", rows: [{ title: "Stays", tap: { fly: 1 }, icon: "hoverboard", tone: "neon" }] }] })!;
  assert.deepEqual(screen.blocks, [{ kind: "text", text: "Words instead" }, { kind: "text", text: "Here" }, { kind: "rows", rows: [{ title: "Stays", icon: "puzzle", tone: "plain" }] }]);
  assert.equal(readScreen({ title: "Newer", blocks: [{ kind: "hologram" }] })!.newer, true);
  assert.equal(readScreen({ title: "Empty", blocks: [] })!.newer, undefined);
  assert.equal(readField({ id: "a", label: "A", kind: "smell" }), undefined);
  assert.equal(readField({ id: "a", label: "A", kind: "choice", options: [{ value: "1", label: "One" }] }), undefined);
});

test("nonsense never throws", () => {
  const nasty = [null, undefined, 0, "x", [], [null], {}, { blocks: "x" }, { title: 4, blocks: [1, [], null] }, { kind: "cards", cards: [{ title: {} }] }, NaN, { do: [null] }];
  for (const value of nasty) {
    for (const read of [readScreen, readReply, readPanel, readTap, readField, readBlocks, readHomeCards, readNotices, readFeatureNews, readFeatureServer, readFeatureSettings, featuresOf]) assert.doesNotThrow(() => read(value));
    for (const kind of [...new Set(KINDS), null]) {
      const keys = ["title", "text", "buttons", "cards", "rows", "songs", "stats", "bars", "tabs", "fields", "spots", "picture", "ratio", "live", "value", "button", "label", "act", "with", "switch"];
      assert.doesNotThrow(() => readBlocks([{ kind, ...Object.fromEntries(keys.map((key) => [key, value])) }, { kind, ...Object.fromEntries(keys.map((key) => [key, [value, value]])) }]));
    }
  }
});

test("each tap reads, and only safe ones", () => {
  const song = sample().blocks[4].songs[0], read = (tap: unknown) => readTap(tap)?.do;
  assert.deepEqual([{ page: "plant", item: "p42" }, { open: "liked" }, { album: "MPREplugin_abcdefghij_-12345678" }, { artist: "UCplugin_abcdefghij_-12345678" }, { web: "https://mint.example/a" }, { play: [song], at: 9 }, { queue: [song] },
    { playlist: { name: "Bouquet", songs: [song.track.id] } }, { copy: "Hi" }, { link: "garden" }, { sheet: { title: "More", blocks: [{ kind: "text", text: "Hi" }] } }, { act: "admin.rain" }].map(read),
  ["page", "open", "album", "artist", "web", "play", "queue", "playlist", "copy", "link", "sheet", "act"]);
  assert.equal((readTap({ play: [song], at: 9 }) as { at: number }).at, 0);
  assert.deepEqual([true, "yes"].map((instead) => readTap({ page: "garden", instead })), [{ do: "page", page: "garden", instead: true }, { do: "page", page: "garden" }]);
  // The library's own albums and artists, as the server names them.
  assert.deepEqual([{ album: "al_WyJhIiwgImIiXQ" }, { artist: "ar_Q2xhdWRl" }].map(read), ["album", "artist"]);
  for (const bad of [{ album: "al_/../x" }, { web: "http://plain.example" }, { web: "https://mint.example@evil.example" }, { web: "data:x" }, { open: "admin" }, { page: "../x" }, { play: [] }, { playlist: { name: "x", songs: ["1"] } }, { album: "../x" }]) assert.equal(readTap(bad), undefined);
  // No sheet inside a sheet, and no tabs.
  const sheet = readTap({ sheet: { title: "One", blocks: [{ kind: "text", text: "Hi" }, { kind: "tabs", tabs: sample().blocks[1].tabs }, { kind: "buttons", buttons: [{ label: "In", tap: { sheet: { title: "Two", blocks: [{ kind: "text", text: "Hi" }] } } }] }] } });
  assert.deepEqual(sheet?.do === "sheet" && sheet.sheet.blocks, [{ kind: "text", text: "Hi" }]);
  assert.deepEqual(readReply({ say: "Done", do: [{ link: "garden" }, { act: "again" }, { web: "https://a.example" }] }), { say: "Done", do: [{ do: "link", page: "garden" }] });
});

test("forms start, and say what is missing under its field", () => {
  const fields = readBlocks([{ kind: "form", act: "a", button: "Save", fields: [{ id: "name", kind: "text", label: "Name", needed: true }, { id: "many", kind: "number", label: "Many", min: 1, max: 5 }, { id: "slide", kind: "slider", label: "Slide", min: 2, max: 4 },
    { id: "wake", kind: "time", label: "Wake", value: "7:30" }, { id: "word", kind: "secret", label: "Word", needed: true, saved: true }, { id: "on", kind: "switch", label: "On" }] }])[0]!;
  assert.ok(fields.kind === "form");
  assert.deepEqual(fieldStart(fields.fields), { name: "", slide: 2, on: false });
  assert.equal(fieldTrouble(fields.fields, { name: " " })?.field, "name");
  assert.equal(fieldTrouble(fields.fields, { name: "Ada", many: 9 })?.field, "many");
  assert.equal(fieldTrouble(fields.fields, { name: "Ada", wake: "25:00" })?.field, "wake");
  assert.equal(fieldTrouble(fields.fields, { name: "Ada", many: 2 }), null);
});

test("a live bar follows its song", () => {
  const bar = { value: 0.6, live: { from: 0.6, to: 0.8 } };
  assert.equal(liveValue(bar), 0.6);
  assert.ok(Math.abs(liveValue(bar, 150, 300) - 0.7) < 1e-9);
  assert.ok(Math.abs(liveValue(bar, 900, 300) - 0.8) < 1e-9);
  assert.equal(liveValue({ value: 0.3 }, 150, 300), 0.3);
});

test("the list of features: none from an older server, and a broken one hides no other", () => {
  assert.deepEqual(featuresOf({ user: {} }), []);
  assert.deepEqual(featuresOf(null), []);
  const all = featuresOf({ features: [{ id: "broken" }, null, garden, { id: "off", name: "Off", on: false, pages: garden.pages, panel: garden.panel, actions: garden.actions, notices: true, unseen: 9 }] });
  assert.deepEqual(all.map(({ id }) => id), ["showcase", "off"]);
  assert.deepEqual(featurePlaces(all).map(({ name, page }) => [name, page.id]), [["Song Garden", "garden"]]);
  assert.deepEqual(featurePanels(all).map(({ name }) => name), ["Plant"]);
  assert.deepEqual([featureActions(all, "song"), featureActions(all, "album")].map((list) => list.map(({ action }) => action.id)), [["plant"], ["best"]]);
  assert.equal(unseenNotices(all), 2);
  assert.equal(unseenNotices(featuresOf({ features: [{ id: "a", name: "A", unseen: 4 }] })), undefined);
});

test("one, three and five places", () => {
  const many = (count: number) => featurePlaces(featuresOf({ features: Array.from({ length: count }, (_, at) => ({ ...garden, id: `f${at}`, name: `F${at}` })) }));
  const counts = (count: number, most: number) => { const { shown, more } = splitPlaces(many(count), most); return [shown.length, more.length]; };
  assert.deepEqual([counts(0, 3), counts(1, 3), counts(3, 3), counts(5, 3), counts(1, 1), counts(3, 1)], [[0, 0], [1, 0], [3, 0], [3, 2], [1, 0], [0, 3]]);
});

test("the kept list tells only about changes, and counts messages", () => {
  let told = 0;
  const heard: unknown[] = [], stop = onFeatures(() => { told++; }), quiet = onFeatureNews((news) => heard.push(news));
  setFeatures({ features: [garden] });
  setFeatures({ features: [{ ...garden }] });
  assert.equal(told, 1);
  tellFeatures({ id: "showcase", notice: { id: 31, title: "In bloom", icon: "flower", picture: null, page: "plant", item: "p42" } });
  assert.equal(currentFeatures()[0]!.unseen, 3);
  featuresSeen();
  assert.equal(currentFeatures()[0]!.unseen, 0);
  tellFeatures({ nonsense: true });
  assert.equal(heard.length, 1);
  stop(); quiet();
  setFeatures(null);
});

test("what was said while the connection was away is asked for again", () => {
  const heard: unknown[] = [], stop = onFeatureNews((news) => heard.push(news));
  assert.deepEqual([false, true, true, false, false, true].map(featuresLive), [false, false, false, false, false, true]);
  stop();
  assert.deepEqual(heard, [{ list: true, missed: true }]);
  assert.ok(newsAbout({ list: true, missed: true }, "any", "page/p1"));
});

test("only what was emptied on purpose is emptied", () => {
  const { fields } = readFeatureSettings({ fields: [{ id: "name", kind: "text", label: "Name" }, { id: "many", kind: "number", label: "Many", min: 1, max: 5, value: 2 }, { id: "wake", kind: "time", label: "Wake" }, { id: "word", kind: "secret", label: "Word", saved: true }, { id: "on", kind: "switch", label: "On" }] });
  assert.deepEqual(writtenValues(fields, { name: "", on: true }, ["many"]), { name: "", many: null });
  assert.deepEqual(writtenValues(fields, { name: "Ada", many: 2, word: "new" }, ["word"]), { name: "Ada", many: 2, word: "new" });
});

test("news names what changed", () => {
  const news = readFeatureNews({ id: "showcase", changed: ["garden", "plant/p42", "home"] })!;
  assert.deepEqual(["garden", "plant/p42", "plant/p1", "home", "panel"].map((place) => newsAbout(news, "showcase", place)), [true, true, false, true, false]);
  assert.equal(newsAbout(readFeatureNews({ id: "showcase", changed: ["plant"] })!, "showcase", "plant/p1"), true);
  assert.equal(newsAbout(news, "other", "garden"), false);
  assert.deepEqual(readFeatureNews({ list: true }), { list: true });
});

test("settings and the administrator's side read", () => {
  const settings = readFeatureSettings({ on: true, notices: false, knows: ["Learns which songs members play."], fields: [{ id: "auto", kind: "switch", label: "Plant", value: true }, { id: "x", kind: "odd", label: "X" }] });
  assert.deepEqual([settings.on, settings.notices, settings.fields.length], [true, false, 1]);
  const server = readFeatureServer({ fields: [{ id: "magic_word", kind: "secret", label: "Magic word", saved: true }], asks: ["Sends messages"], services: [{ id: "painter", name: "Painter", state: "down" }, {}],
    schedule: [{ id: "night", name: "Rest", last: "2026-12-01T04:00:00Z", next: "soon", trouble: null }], waiting: 4, pages: [{ id: "manage", name: "Look after the gardens" }] });
  assert.deepEqual([server.fields[0], server.services[0]!.ok, server.schedule[0]!.next, server.waiting, server.pages[0]!.admin], [{ id: "magic_word", label: "Magic word", kind: "secret", saved: true }, false, null, 4, true]);
  assert.equal(readNotices({ notices: [{ id: 1, feature: "showcase", title: "In bloom" }, {}] }).length, 1);
  assert.equal(readHomeCards({ cards: [{ feature: "showcase", card: { title: "Garden" } }, { feature: "x" }] }).length, 1);
});

test("a page's address opens the same page in both apps", () => {
  for (const [id, page, item] of [["showcase", "garden", undefined], ["showcase", "plant", "p42"]] as const) {
    const web = `https://mint.example${pluginPath(id, page, item)}`, target = { host: "mint.example", kind: "plugin", id, page, ...(item ? { item } : {}) };
    assert.deepEqual([linkTarget(web), linkTarget(appLink(web))], [target, target]);
  }
  for (const bad of ["plugin/showcase", "plugin/Show/garden", "plugin/a/b/c/d", "plugin/a/b/%2e%2e"]) assert.equal(linkTarget(`https://mint.example/app/${bad}`), null);
  const look = featureLook(THEMES.find(({ id }) => id === "press")!.theme, true);
  assert.equal(featureScreenPath("showcase", "plant", "p42", look), "/api/features/showcase/screen/plant/p42?ui=1&look=press&light=1&wide=1");
  assert.equal(featureHomePath(look), `/api/features/home?${look}`);
});

test("icons: unknown ones are the puzzle piece, and pixel themes have their own", () => {
  assert.deepEqual([featureIcon("flower"), featureIcon("hoverboard"), featureIcon(null)], ["flower", "puzzle", undefined]);
  assert.equal(new Set(FEATURE_ICONS).size, FEATURE_ICONS.length);
  for (const name of ["sprout", "flower", "droplet", "bell", "puzzle"]) assert.ok(pixelPath(name));
});

test("menu actions are only offered for what a plugin can be asked about", () => {
  const song = "0b8f6c1e-5a1d-4c3e-9a57-3d1f6f0c2b11";
  assert.deepEqual([canAct("song", song), canAct("song", "dQw4w9WgXcQ"), canAct("album", "al_WyJhIiwgImIiXQ"), canAct("album", "../x"), canAct("album", undefined)], [true, false, true, false, false]);
  assert.deepEqual(savedOfAlbum({ tracks: [{ library: { trackId: song } }, { library: null }, { library: { trackId: "nope" } }, null] }), [song]);
  assert.deepEqual(savedOfAlbum(null), []);
});

test("a page that begins with a heading says its title once", () => {
  const { blocks } = readScreen({ title: "Flower book", blocks: [{ kind: "heading", title: "Flower book", text: "7 plants" }, { kind: "text", text: "Hi" }] })!;
  assert.deepEqual(screenHead({ title: "Flower book", blocks }), { title: "Flower book", text: "7 plants", blocks: [{ kind: "text", text: "Hi" }] });
  assert.deepEqual(screenHead({ title: "Flower book", blocks: blocks.slice(1) }), { title: "Flower book", blocks: [{ kind: "text", text: "Hi" }] });
});

test("the button that turns the singer down is there when a plugin brings it, and as before on an older server", () => {
  const voice = { feature: "karaoke", name: "Sing along", icon: "singer" };
  assert.deepEqual(voiceOf({ voice }), voice);
  assert.deepEqual([voiceOf({ voice: null }), voiceOf({ voice: {} }), voiceOf({ voice: "yes" })], [null, null, null]);
  assert.deepEqual([voiceOf({ features: [] }), voiceOf(undefined)], [{ name: "Sing", icon: "singer" }, { name: "Sing", icon: "singer" }]);
  let heard = 0;
  const stop = onFeatures(() => heard++);
  setFeatures({ voice: null });
  assert.equal(currentVoice(), null);
  setFeatures({ voice }); setFeatures({ voice });
  assert.deepEqual([currentVoice()?.name, heard], ["Sing along", 2]);
  setFeatures({}); stop();
});

test("the large files of a plugin, and what it can't do without", () => {
  const pack = { id: "demucs", name: "Demucs", about: "The model", setting: "way", value: "demucs", chosen: true, bytes: 200, size: "179 MB", state: "fetching", got: 50, note: null };
  const { packs, needs } = readFeatureServer({ packs: [pack, { ...pack, id: "roformer", state: "unfit", got: null, chosen: false, note: "No card" }, { ...pack, state: "exploded" }], needs: ["karaoke", 7] });
  assert.deepEqual(packs.map(({ id, state, done, chosen, note }) => [id, state, done, chosen, note]), [["demucs", "fetching", 0.25, true, undefined], ["roformer", "unfit", 0, false, "No card"]]);
  assert.deepEqual(needs, ["karaoke"]);
  assert.deepEqual([readFeatureServer({}).packs, readFeatureServer({}).needs], [[], []]);
});
