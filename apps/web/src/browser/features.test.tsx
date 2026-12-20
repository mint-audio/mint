import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, test } from "node:test";
import * as React from "react";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { readPanel, readScreen } from "@mint/client/feature-ui";
import { featuresOf, setFeatures, type Feature } from "@mint/client/features";
import { THEMES } from "@mint/client/theme";
import { ToastProvider } from "@/components/ui/toast";
import { adminPlaceOf, browserSettingsSections, resolveManageTab } from "@/lib/app-routes";
import { redrawnSize } from "@/lib/covers";
import { FeatureActions, featureAlbumItems } from "./features/actions";
import { featureBrings, FeaturePacks } from "./features/admin";
import { FeatureBell } from "./features/bell";
import { Blocks } from "./features/blocks";
import { FeatureHomeCards } from "./features/home";
import { FeaturePage } from "./features/page";
import { FeaturePanelCard } from "./features/panel";
import { FeaturePlaces, FeatureTiles } from "./features/places";
import { FeatureSettings } from "./features/settings";
import { FeatureSurface, pageHref, tapHref } from "./features/surface";
import { browserRoute } from "./routes";
import { browserSession } from "./auth-api";
import { LyricsPanel } from "@/components/app/player-panels";

function render(element: ReactElement) {
  const before = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try { return renderToStaticMarkup(createElement(ToastProvider, null, element)); }
  finally { if (before) Object.defineProperty(globalThis, "React", before); else Reflect.deleteProperty(globalThis, "React"); }
}
const song = "11111111-1111-4111-8111-111111111111";
const page = (id: string, more: object = {}) => ({ id, name: `Page ${id}`, icon: "flower", menu: false, admin: false, ...more });
const garden = (more: object = {}) => ({ id: "garden", name: "Song Garden", icon: "flower", colors: ["#1f8f5f", "#e8a93a"], on: true, pages: [page("bed", { menu: true }), page("plant")], home: true,
  panel: { name: "Plant", icon: "sprout" }, actions: [{ id: "plant", name: "Plant in my garden", icon: "sprout", on: ["song", "album"] }], notices: true, unseen: 2, ...more });
const other = (id: string) => garden({ id, name: `Other ${id}`, panel: null, actions: [], notices: false, unseen: 0 });
const feature = (more: object = {}): Feature => featuresOf({ features: [garden(more)] })[0]!;
const blocks = (...list: unknown[]) => render(createElement(FeatureSurface, { feature: feature(), from: { place: "page", page: "bed" }, children: createElement(Blocks, { blocks: readPanel({ blocks: list }).blocks }) }));
afterEach(() => setFeatures({}));

test("each of the fifteen blocks is drawn with Mint's own parts", () => {
  const picture = "/api/plugins/22222222-2222-4222-8222-222222222222/picture?url=a.png&key=b";
  assert.match(blocks({ kind: "hero", kicker: "Song Garden", title: "Ada’s garden", text: "12 plants", picture, buttons: [{ label: "Water", tone: "main", tap: { act: "water" } }] }), /collection-hero.*<h1[^>]*>Ada’s garden<\/h1>.*12 plants.*Water/s);
  assert.match(blocks({ kind: "heading", title: "Diary", button: { label: "More", tap: { page: "plant" } } }), /<h2[^>]*>Diary<\/h2>.*<button.*More/s);
  assert.match(blocks({ kind: "text", text: "Grown **slowly**" }), /Grown .*<strong[^>]*>slowly<\/strong>/);
  assert.match(blocks({ kind: "notice", tone: "danger", title: "Frost", text: "Cover your plants." }), /role="alert".*Frost.*Cover your plants\./s);
  assert.match(blocks({ kind: "scene", picture, ratio: 1.6, alt: "A bed", spots: [{ x: 0.2, y: 0.5, w: 0.1, h: 0.3, label: "Tulip, in bloom", tap: { page: "plant", item: "p1" } }] }), /aspect-ratio:1\.6.*left:20%;top:50%;width:10%;height:30%.*href="\/app\/plugin\/garden\/plant\/p1" aria-label="Tulip, in bloom"|aria-label="Tulip, in bloom"/s);
  for (const as of ["shelf", "grid"]) assert.match(blocks({ kind: "cards", title: "Growing", as, cards: [{ title: "Tulip", text: "Bud", badge: "New", picture, tap: { page: "plant" } }, { title: "Rose", icon: "flower" }] }), /media-tile.*New.*href="\/app\/plugin\/garden\/plant".*Tulip.*feature-sleeve.*Rose/s);
  assert.match(blocks({ kind: "cards", as: "feature", cards: [{ kicker: "This week", title: "Bouquet", tap: { act: "tie" } }] }), /feature-card.*This week.*Bouquet.*<button/s);
  assert.match(blocks({ kind: "rows", title: "Plants", rows: [{ title: "Tulip", text: "Bud", value: "Day 3", tap: { page: "plant" } }, { title: "Keep warm", switch: { on: true, act: "warm" } }] }), /href="\/app\/plugin\/garden\/plant".*Tulip.*Day 3.*role="switch"[^>]*aria-checked="true"|aria-checked="true"[^>]*role="switch"/s);
  assert.match(blocks({ kind: "songs", title: "Thirsty", numbered: true, songs: [{ track: { id: song, title: "Clair de Lune", artist: "Claude Debussy", seconds: 300 }, note: "6 days" }] }), /aria-label="Play Clair de Lune".*6 days · .*Claude Debussy.*5:00.*More options for Clair de Lune/s);
  assert.match(blocks({ kind: "stats", stats: [{ value: "12", label: "plants" }] }), /<dt[^>]*>.*plants.*<dd[^>]*>12<\/dd>/s);
  assert.match(blocks({ kind: "progress", label: "To bloom", value: 0.6 }), /role="progressbar" aria-label="To bloom"[^>]*aria-valuenow="60".*width:60%/s);
  assert.match(blocks({ kind: "progress", label: "Live", live: { from: 0.6, to: 0.8 } }), /aria-valuenow="60"/, "nothing plays, so it stands at the start");
  assert.match(blocks({ kind: "bars", title: "Waterings", bars: [{ label: "Mon", value: 2, text: "2 waterings" }, { label: "Tue", value: 4 }] }), /aria-label="Mon: 2 waterings".*height:50%.*height:100%/s);
  assert.match(blocks({ kind: "tabs", tabs: [{ name: "Bed", page: "bed" }, { name: "Plant", page: "plant" }] }), /href="\/app\/plugin\/garden\/bed"[^>]*aria-current="page"|aria-current="page"[^>]*href="\/app\/plugin\/garden\/bed"/);
  assert.match(blocks({ kind: "buttons", buttons: [{ label: "Dig up", tone: "danger", tap: { act: "dig" } }] }), /<button[^>]*>.*Dig up/s);
  assert.match(blocks({ kind: "empty", icon: "sprout", title: "Nothing here yet", text: "Finish any song." }), /Nothing here yet.*Finish any song\./s);
  assert.match(blocks({ kind: "text", text: "[Seeds](https://seeds.example/a) and [Home](/app)" }), /<a href="https:\/\/seeds\.example\/a"(?!.*href="\/app").*Home/s, "only to other sites, as on the phone");
  assert.match(blocks({ kind: "cards", as: "shelf", cards: [{ title: "Tulip" }] }), /<ul class="[^"]*max-md:overflow-x-auto[^"]*md:grid/, "without a title it still goes sideways on a phone");
  assert.equal(blocks({ kind: "hologram", title: "Later" }).includes("Later"), false, "a block of a later Mint is left out");
});

test("a creature is drawn with its lines, its words and its buttons, and a broken one isn't", () => {
  const pet = { name: "Pip", about: "Pip is well.", frames: ["(o.o)\n ~   ", "(-.-)\n ~   "], color: "#1f8f5f", say: { id: "1", text: "I like this one." }, tap: { act: "pet" }, buttons: [{ label: "Visit", tap: { page: "plant" } }] };
  const drawn = blocks({ kind: "companion", companion: pet });
  for (const shown of [/aria-label="Pip\. Pip is well\."/, /\(o\.o\)\n ~ {3}<\/pre>/, /I like this one/, /Visit/]) assert.match(drawn, shown);
  assert.doesNotMatch(blocks({ kind: "companion", companion: { name: "Pip", frames: [] } }), /Pip/);
  assert.deepEqual(featureBrings(feature({ companion: true, home: false, panel: null, actions: [], notices: false })), ["Pages of its own", "A companion"]);
});

test("each of the seven fields is drawn, and the shared sample too", () => {
  const html = blocks({ kind: "form", act: "save", button: "Save", fields: [
    { id: "a", kind: "text", label: "Name", value: "Ada", help: "Only you see it." }, { id: "b", kind: "text", long: true, label: "Story" }, { id: "c", kind: "number", label: "Days", min: 1, max: 9, value: 3 }, { id: "d", kind: "slider", label: "Size", min: 0, max: 10, value: 4 },
    { id: "e", kind: "choice", label: "Day", value: "sun", options: [{ value: "sat", label: "Saturday" }, { value: "sun", label: "Sunday" }] }, { id: "f", kind: "switch", label: "Wrap", value: true }, { id: "g", kind: "time", label: "At", value: "09:30" }, { id: "h", kind: "secret", label: "Key", saved: true }] });
  for (const part of ['value="Ada"', "Only you see it.", "<textarea", 'type="number"', 'type="range"', "Saturday", 'role="switch"', 'type="time"', 'type="password"', "Saved. Write a new one to change it."]) assert.ok(html.includes(part), part);
  const sample = readScreen(JSON.parse(readFileSync(new URL("../../../../packages/client/tests/fixtures/feature-screen.sample.json", import.meta.url), "utf8")))!;
  assert.match(render(createElement(FeatureSurface, { feature: feature(), from: { place: "page", page: "bed" }, children: createElement(Blocks, { blocks: sample.blocks }) })), /Ada’s garden.*Thirsty today/s);
});

test("a Mint without features looks as it did", async () => {
  const none = [createElement(FeaturePlaces), createElement(FeaturePlaces, { account: true }), createElement(FeatureTiles, { grid: true }), createElement(FeatureHomeCards), createElement(FeatureBell), createElement(FeaturePanelCard, { song }), createElement(FeatureSettings),
    createElement(FeatureActions, { item: { id: song, type: "track", title: "Song" }, close: () => undefined, className: "" })];
  const empty = render(createElement("i"));
  for (const part of none) assert.equal(render(part).replace(/<div class="space-y-6"><\/div>/, ""), empty.replace("<i></i>", ""));
  for (const id of [song, "al_WyJBIiwiQiJd", "MPREb_abc123"]) assert.deepEqual(featureAlbumItems(id, "Album"), []);
  // An older server's session has no word about them.
  const user = { id: song, name: "Ada", email: "ada@example.test", role: "user", status: "active" };
  await browserSession((async () => Response.json({ user, sources: [] })) as typeof fetch);
  assert.ok(!render(createElement(FeaturePlaces)).includes("<a"));
  await browserSession((async () => Response.json({ user, features: [garden(), { broken: true }] })) as typeof fetch);
  assert.ok(render(createElement(FeaturePlaces)).includes('href="/app/plugin/garden/bed"'));
});

test("one, three and five features find room, and one turned off is only in Settings", () => {
  const places = () => [...render(createElement(FeaturePlaces)).matchAll(/<a[^>]*aria-label="([^"]+)"/g)].map(([, name]) => name);
  setFeatures({ features: [garden()] });
  assert.deepEqual(places(), ["Song Garden"]);
  assert.match(render(createElement(FeaturePlaces)), /New messages/);
  assert.match(render(createElement(FeatureBell)), /Messages \(2 new\)/);
  setFeatures({ features: [garden(), other("b"), other("c")] });
  assert.deepEqual(places(), ["Song Garden", "Other b", "Other c"]);
  setFeatures({ features: [garden(), other("b"), other("c"), other("d"), other("e")] });
  assert.deepEqual(places(), ["Song Garden", "Other b", "Other c", "More"]);
  setFeatures({ features: [garden({ on: false })] });
  assert.deepEqual(places(), []);
  assert.ok(!render(createElement(FeatureBell)).includes("button") && !render(createElement(FeaturePanelCard, { song })).includes("Plant"));
  assert.match(render(createElement(FeatureSettings)), /Use Song Garden.*aria-checked="false"|aria-checked="false"/s);
  assert.match(render(createElement(FeaturePage, { id: "garden", page: "bed" })), /This isn’t here any more\..*href="\/app"/s);
});

test("menus know their entries before they open", () => {
  setFeatures({ features: [garden()] });
  const menu = (item: object) => render(createElement(FeatureActions, { item: { id: song, type: "track", title: "Song", ...item } as never, close: () => undefined, className: "" }));
  assert.match(menu({}), /role="menuitem"[^>]*>Plant in my garden/);
  assert.ok(menu({ type: "album" }).includes("Plant in my garden") && !menu({ type: "artist" }).includes("Plant") && !menu({ id: "yt:abc" }).includes("Plant"), "songs that aren't in the library have no entry");
  for (const id of [song, "al_WyJBIiwiQiJd", "MPREb_abc123"]) assert.deepEqual(featureAlbumItems(id, "Album").map(({ label }) => label), ["Plant in my garden"]);
});

test("pages have addresses, and those for administrators are in the admin portal", () => {
  const at = (path: string, search = "") => browserRoute(path, new URLSearchParams(search), true);
  assert.deepEqual(at("/app/plugin/garden/plant/p_1"), { kind: "plugin", id: "garden", page: "plant", item: "p_1" });
  assert.deepEqual(at("/app/plugin/song_garden/flower_book/p_1"), { kind: "plugin", id: "song_garden", page: "flower_book", item: "p_1" });
  assert.deepEqual(at("/app/manage", "tab=plugin:song_garden"), { kind: "admin-plugin", id: "song_garden" });
  assert.deepEqual(at("/app/plugin/garden/bed/"), { kind: "plugin", id: "garden", page: "bed", item: undefined });
  assert.equal(at("/app/plugin/garden/../../x").kind, "not-found");
  assert.deepEqual(at("/app/manage", "tab=plugin:garden"), { kind: "admin-plugin", id: "garden" });
  assert.equal(resolveManageTab("plugin:garden"), "plugins");
  // A plugin's own pages belong to Plugins, and what not every server uses to More.
  assert.deepEqual([null, "plugin:garden", "dj", "sources", "jobs", "health", "stations", "wrapped", "more"].map(adminPlaceOf), ["requests", "plugins", "plugins", "plugins", "jobs", "health", "more", "more", "more"]);
  assert.ok((browserSettingsSections as readonly string[]).includes("plugins"));
  const mine = feature({ pages: [page("bed", { menu: true }), page("care", { admin: true })] });
  assert.equal(pageHref(mine, "bed", "x"), "/app/plugin/garden/bed/x");
  assert.equal(pageHref(mine, "care", "x"), "/app/manage?tab=plugin%3Agarden&page=care&item=x");
  assert.equal(tapHref({ do: "open", open: "liked" }, mine), "/app/collection?tab=likes");
  assert.equal(tapHref({ do: "act", act: "water" } as never, mine), undefined);
  assert.deepEqual(featureBrings(mine), ["Pages of its own", "A card on Home", "Beside the player", "In song menus", "Messages"]);
});

test("a picture that isn't a square keeps its shape when a theme redraws it", () => {
  assert.deepEqual(redrawnSize(500, 500, 32), [32, 32]);
  assert.deepEqual(redrawnSize(600, 500, 32), [32, 32], "a cover that is nearly square stays one");
  assert.deepEqual(redrawnSize(1600, 1000, 32), [102, 64], "and gets twice the detail");
  assert.deepEqual(redrawnSize(1000, 1600, 64), [128, 205]);
  assert.deepEqual(redrawnSize(5000, 500, 64), [384, 128]);
});

test("features are drawn only with the theme's own colours, corners and fonts", () => {
  const folder = new URL("./features/", import.meta.url);
  for (const name of readdirSync(folder)) {
    const source = readFileSync(new URL(name, folder), "utf8");
    // A song's own colour, from its cover, is the one exception.
    assert.doesNotMatch(source, /#[0-9a-f]{3,8}\b(?=["'`\s;)])|rgba?\(|hsla?\((?!\$\{hue\})|rounded-\[|font-\[|fontFamily|borderRadius/i, name);
    for (const { id } of THEMES) if (id !== "mint") assert.ok(!source.includes(`"${id}"`), `${name} names the theme ${id}`);
  }
});

test("the button under the lyrics is the plugin's, and gone without one", () => {
  const state = { track: { id: song, type: "track", title: "Song", artist: "Ada", thumb: null }, sing: 20, singCopy: "ready", time: 0, playing: true } as never;
  const lyrics = (session: object) => { setFeatures(session); return render(createElement(LyricsPanel, { state, command: () => undefined })); };
  assert.match(lyrics({ voice: { feature: "karaoke", name: "Sing along", icon: "singer" } }), /aria-pressed="true"[^>]*>.*Sing along.*aria-label="Voice"/s);
  assert.match(lyrics({}), /aria-pressed="true"[^>]*>.*Sing<\/button>/s, "an older server has it built in");
  assert.doesNotMatch(lyrics({ voice: null }), /Sing|Voice/);
  // It was waiting for its copy when the plugin went away.
  setFeatures({ voice: null });
  assert.doesNotMatch(render(createElement(LyricsPanel, { state: { ...state as object, singCopy: "waiting" } as never, command: () => undefined })), /Separating the singer/);
});

test("the files a plugin needs say how large they are, how far they are and why not", () => {
  const pack = { id: "demucs", name: "Demucs", chosen: true, size: "179 MB", done: 0, state: "missing" as const }, none = () => undefined;
  const packs = (...packs: object[]) => render(createElement(FeaturePacks, { packs: packs.map((more) => ({ ...pack, ...more })), busy: false, fetch: none, stop: none }));
  assert.match(packs({}), /Demucs.*179 MB.*aria-label="Fetch Demucs"[^>]*>.*Download/s);
  assert.match(packs({ state: "fetching", done: 0.426 }), /Stop.*role="progressbar"[^>]*aria-valuenow="42".*42%/s);
  assert.match(packs({ state: "failed", note: "The connection was lost." }), /The connection was lost\..*Try again/s);
  const unfit = packs({ state: "unfit", note: "RoFormer needs an NVIDIA graphics card." });
  assert.ok(unfit.includes("needs an NVIDIA") && !unfit.includes("<button"));
  assert.ok(packs({ state: "ready" }).includes("Here") && !packs({ state: "ready" }).includes("<button"));
  // The other way's files only as long as they take room.
  assert.ok(!packs({ chosen: false }).includes("Demucs") && packs({ chosen: false, state: "ready" }).includes("Not used any more"));
});
