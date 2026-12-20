import assert from "node:assert/strict";
import { test } from "node:test";
import { betterSpelling, canonicalRecordingTitle, searchSuggestions, uniqueRecordingResults } from "../src/search-identity";

const row = (id: string, title: string, extra = {}) => ({
  id, title, artist: "The Neighbourhood", album: null, durationSec: 200, ...extra,
});

test("upload tags do not change a recording title but version words do", () => {
  assert.equal(canonicalRecordingTitle("Paradise (Official Audio)"), "paradise");
  assert.equal(canonicalRecordingTitle("Paradise [Official Music Video]"), "paradise");
  assert.equal(canonicalRecordingTitle("Paradise (Live)"), "paradise live");
  assert.equal(canonicalRecordingTitle("(Official Audio)"), "official audio");
});

test("alternate-title recordings collapse unless duration or album conflict", () => {
  const plain = row("a", "Paradise"), tagged = row("b", "Paradise (Official Audio)", { durationSec: 201 });
  assert.deepEqual(uniqueRecordingResults([], [plain, tagged]).map((item) => item.id), ["a"]);
  const playable = { ...tagged, existing: { id: "t", playable: true } };
  assert.deepEqual(uniqueRecordingResults([], [plain, playable]).map((item) => item.id), ["b"]);
  assert.equal(uniqueRecordingResults([], [plain, { ...tagged, durationSec: 260 }]).length, 2);
  assert.equal(uniqueRecordingResults([], [{ ...plain, album: "I Love You." }, { ...tagged, album: "Other" }]).length, 2);
  assert.equal(uniqueRecordingResults([], [plain, row("c", "Paradise (Live)")]).length, 2);
});

test("suggestions complete the typed letters once each, recent searches first", () => {
  const names = ["Echo Garden", "Garden Lights (Official Audio)", "Gárden Lights", "Other", "Garden"];
  assert.deepEqual(searchSuggestions("gard", ["garden party", "unrelated"], names),
    ["garden party", "Garden Lights", "Garden", "Echo Garden"]);
  assert.deepEqual(searchSuggestions("Garden", [], names), ["Garden Lights", "Echo Garden"]);
  assert.deepEqual(searchSuggestions("gard", [], names, 1), ["Garden Lights"]);
  assert.deepEqual(searchSuggestions("g", ["garden party"], names), []);
  assert.deepEqual(searchSuggestions("arden", [], names), []);
});

test("a better spelling is only offered when it changes the words", () => {
  assert.equal(betterSpelling("ecko garden", undefined, "echo garden"), "echo garden");
  assert.equal(betterSpelling("echo garden", "Echo Gárden"), null);
  assert.equal(betterSpelling("echo garden", null), null);
});
