import assert from "node:assert/strict";
import test from "node:test";
import { enhanceApi, enhancePicks, keptOrder, mixEntries, mixTarget, isEnhanced } from "../src/enhance";
import { playlistMenu, type PlaylistAbout, type PlaylistAct } from "../src/playlist-menu";

const acts: PlaylistAct[] = ["play", "shuffle", "save", "enhance", "add", "order", "edit", "rules", "covers", "addTo", "download", "share", "visibility", "pin", "folder", "copy", "keepOut", "leave", "delete"];
const all = Object.fromEntries(acts.map((act) => [act, true])), mix = { key: "mix:list", label: "Mix it" };
const labels = (about: PlaylistAbout, can: object = all) => playlistMenu(about, can, [mix]).map(({ label }) => label);

test("a playlist of your own offers everything, plugins included, in one order", () => {
  assert.deepEqual(labels({ role: "owner", rules: null, onProfile: true, saved: true, pinned: false, artworkUrl: "/a", enhanced: false }), [
    "Play", "Shuffle", "Enhance", "Mix it", "Add songs", "Add to another playlist", "Reorder songs", "Edit details", "Use album covers", "Download", "Share", "Make private", "Pin to top", "Move to folder",
    "Make a copy", "Don’t recommend these songs", "Delete playlist"]);
});

test("a menu offers only what can be done with that playlist, there", () => {
  const found = labels({ role: "viewer", rules: null, onProfile: true, saved: false });
  assert.equal(found[2], "Save to Your Library");
  for (const label of ["Add songs", "Edit details", "Share", "People", "Make private", "Leave playlist", "Delete playlist", "Pin to top"]) assert.ok(!found.includes(label), label);
  const smart = labels({ role: "owner", rules: { limit: 5 }, onProfile: true, saved: true });
  assert.ok(smart.includes("Choose what goes in") && !smart.includes("Enhance") && !smart.includes("Make private") && !smart.includes("Add songs"));
  assert.deepEqual(labels({ liked: true }), ["Play", "Shuffle", "Mix it", "Add to a playlist", "Download"]);
  assert.deepEqual(labels({ role: "editor", rules: null, saved: true }, { add: true, delete: true, leave: true }), ["Mix it", "Add songs", "Leave playlist"]);
});

const song = (id: string) => ({ id, artist: id });
test("one suggestion follows every second song and leftovers trail the playlist", () => {
  const merged = mixEntries(["a", "b", "c"].map((id) => ({ key: id, track: song(id) })), ["x", "y"].map((id) => ({ track: song(id), reason: "r" })));
  assert.deepEqual(merged.map((row) => row.key), ["a", "b", "enhanced:x", "c", "enhanced:y"]);
  assert.deepEqual(merged.map((row) => isEnhanced(row.key)), [false, false, true, false, true]);
  assert.deepEqual([mixTarget(1), mixTarget(20), mixTarget(500)], [3, 10, 30]);
  // Kept, they stay where they were shown, and what somebody else added meanwhile comes last.
  const now = ["a", "b", "c", "other"].map((id) => ({ entryId: id, trackId: id })).concat({ entryId: "new", trackId: "x" });
  assert.deepEqual(keptOrder(merged, new Set(["a", "b", "c"]), now), ["a", "b", "new", "c", "other"]);
  assert.equal(keptOrder([merged[0]!], new Set(["a"]), [now[0]!]), null);
});

test("suggestions are drawn from the whole playlist and never repeat its songs", () => {
  const songs = Array.from({ length: 100 }, (_, i) => song(`s${i}`)), seeds = new URL(enhanceApi(songs, false), "http://x").searchParams.getAll("seed");
  assert.deepEqual([seeds.length, seeds[0], seeds[19]], [20, "s0", "s95"]);
  assert.deepEqual(new URL(enhanceApi(songs.slice(0, 2), true), "http://x").searchParams.getAll("seed"), ["s0", "s1"]);
  const picks = enhancePicks({ explanation: "Alike", items: ["s1", "x", "y", "z"].map((id) => ({ track: song(id) })) }, songs, ["y"], 100, false);
  assert.deepEqual(picks, [{ track: song("x"), reason: "Alike" }, { track: song("z"), reason: "Alike" }]);
  assert.throws(() => enhancePicks({ error: "no" }, songs, [], 1, false));
});
