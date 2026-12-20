import assert from "node:assert/strict";
import { test } from "node:test";
import { choose, fieldsFor, isChosen, smartChoices, smartPresets, smartRules } from "../src/smart-playlists.ts";

test("rules keep an explicit no, drop blanks and check numbers", () => {
  const rules = { order: "artist", limit: "100", liked: false, title: "   ", artist: " Sol " };
  assert.deepEqual(smartRules(rules), { order: "artist", limit: 100, liked: false, artist: "Sol" });
  assert.throws(() => smartRules({ ...rules, minBpm: "110", maxBpm: "105" }), /BPM/);
  assert.throws(() => smartRules({ ...rules, minYear: "2000.5" }), /From year/);
  assert.throws(() => smartRules({ ...rules, limit: "" }), /Most songs/);
});

test("every ready-made list is valid and shows its choices as picked", () => {
  for (const { rules } of smartPresets) {
    assert.deepEqual(smartRules(rules), rules);
    for (const { options } of smartChoices) assert.equal(options.filter((option) => isChosen(rules, option)).length, 1);
  }
});

test("picking a choice replaces the one before it and leaves other rules alone", () => {
  const played = smartChoices.find(({ label }) => label === "Played")!.options;
  const never = choose({ order: "newest", limit: 50, notPlayedWithinDays: 30, codec: "flac" }, played[2]!);
  assert.deepEqual(never, { order: "newest", limit: 50, neverPlayed: true, codec: "flac" });
  assert.deepEqual(choose(never, played[0]!), { order: "newest", limit: 50, codec: "flac" });
  assert.ok(isChosen({ neverPlayed: false }, played[0]!));
  assert.deepEqual(fieldsFor(never).filter((field) => field.rare).map(({ key }) => key), ["codec"]);
});
