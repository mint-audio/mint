import assert from "node:assert/strict";
import { test } from "node:test";
import { createFeatureRun, type FeatureHands } from "../src/feature-run";
import type { Tap } from "../src/feature-ui";

function hands(more: Partial<FeatureHands> = {}) {
  const log: unknown[] = [], note = (name: string) => (...values: unknown[]) => { log.push([name, ...values]); };
  const does: FeatureHands = { feature: { id: "showcase", name: "Song Garden" }, from: { place: "page", page: "garden" }, request: async (...asked) => { log.push(["request", ...asked]); return {}; },
    say: (message, failed) => { log.push(["say", message, !!failed]); }, ask: async () => true, page: note("page"), open: note("open"), album: note("album"), artist: note("artist"), web: note("web"), play: note("play"), queue: note("queue"),
    playlist: async (...made) => { log.push(["playlist", ...made]); return () => undefined; }, copy: async (text) => { log.push(["copy", text]); return true; }, link: (page, item) => `https://mint.example/app/plugin/showcase/${page}${item ? `/${item}` : ""}`,
    sheet: note("sheet"), close: note("close"), show: note("show"), reload: note("reload"), ...more };
  return { log, run: createFeatureRun(() => does, () => "press-1") };
}

test("each tap does its thing", async () => {
  const { log, run } = hands(), taps: Tap[] = [{ do: "page", page: "plant", item: "p42" }, { do: "open", open: "liked" }, { do: "album", id: "a" }, { do: "artist", id: "b" }, { do: "web", url: "https://a.example/" },
    { do: "play", songs: [], at: 0 }, { do: "queue", songs: [] }, { do: "playlist", name: "Bouquet", songs: ["1"] }, { do: "copy", text: "Hi" }, { do: "link", page: "garden" }, { do: "sheet", sheet: { title: "S", blocks: [] } }];
  for (const tap of taps) await run.press("x", tap);
  assert.deepEqual(log.filter((entry) => (entry as string[])[0] !== "say").map((entry) => (entry as unknown[]).slice(0, 2)), [["page", "plant"], ["open", "liked"], ["album", "a"], ["artist", "b"], ["web", "https://a.example/"], ["play", []], ["queue", []],
    ["playlist", "Bouquet"], ["copy", "Hi"], ["copy", "https://mint.example/app/plugin/showcase/garden"], ["sheet", { title: "S", blocks: [] }]]);
});

test("a page that is gone gives its place to another", async () => {
  const { log, run } = hands({ request: async () => ({ do: [{ page: "garden", instead: true }] }) });
  await run.press("dig", { do: "act", act: "dig" });
  assert.deepEqual(log, [["page", "garden", undefined, true]]);
});

test("a double press asks once, and the button is free again afterwards", async () => {
  let free = () => undefined as void, asked = 0;
  const { run } = hands({ request: () => { asked++; return new Promise((resolve) => { free = () => resolve({}); }); } });
  const first = run.press("water", { do: "act", act: "water" }), second = run.press("water", { do: "act", act: "water" });
  await second;
  assert.deepEqual([asked, run.busy("water"), run.busy("other")], [1, true, false]);
  free(); await first;
  assert.equal(run.busy("water"), false);
});

test("what asks first can be refused", async () => {
  const no = hands({ ask: async () => false }), tap: Tap = { do: "act", act: "dig", ask: { title: "Dig it up?" } };
  await no.run.press("dig", tap);
  assert.deepEqual(no.log, []);
  const yes = hands();
  await yes.run.press("dig", tap);
  assert.deepEqual(yes.log, [["request", "/api/features/showcase/act", "POST", { act: "dig", from: { place: "page", page: "garden" }, press: "press-1" }]]);
  // The answer may hold a page, so the plugin learns how it will look.
  const dressed = hands({ look: "ui=1&look=press&light=1&wide=0" });
  await dressed.run.press("dig", tap);
  assert.equal((dressed.log[0] as string[])[1], "/api/features/showcase/act?ui=1&look=press&light=1&wide=0");
});

test("an answer speaks, closes, shows and goes on", async () => {
  const { log, run } = hands({ request: async () => ({ say: "Watered", close: true, refresh: true, do: [{ link: "garden" }] }) });
  assert.deepEqual(await run.send("f", { act: "water", with: { plant: "p42" } }, { much: 2 }), { ok: true });
  assert.deepEqual(log.map((entry) => (entry as string[])[0]), ["say", "close", "reload", "copy", "say"]);
  const shown = hands({ request: async () => ({ refresh: true, screen: { title: "New", blocks: [{ kind: "text", text: "Hi" }] } }) });
  await shown.run.press("f", { do: "act", act: "a" });
  assert.deepEqual(shown.log.map((entry) => (entry as string[])[0]), ["show"]);
});

test("a failed press says why, and a form learns which field", async () => {
  const bad = hands({ request: async () => { throw Object.assign(new Error("That name is taken."), { field: "name" }); } });
  assert.deepEqual(await bad.run.send("form", { act: "rename" }, { name: "Ada" }), { ok: false, error: "That name is taken.", field: "name" });
  await bad.run.press("b", { do: "act", act: "rename" });
  assert.deepEqual(bad.log, [["say", "That name is taken.", true]]);
});

test("a copy that the phone already talked about adds no message", async () => {
  const { log, run } = hands({ copy: async () => null });
  await run.press("c", { do: "copy", text: "Hi" });
  assert.deepEqual(log, []);
});
