import assert from "node:assert/strict";
import test from "node:test";
import { choosingNow, hasChoice, inOrder, limitText, mySources, offerFrom, offerLabel, qualityLabel, qualitySchema, songChoice, sourceCompare, shareLabel, sourceLine, sourceSettings, sourceStats, speedLabel, startLabel, successOf, usualQuality } from "../src/choosing";

const quality = (given: object) => qualitySchema.parse(given);

test("a quality is said in a few words", () => {
  assert.equal(qualityLabel(quality({ codec: "flac", lossless: true, sampleRate: 96000, bitDepth: 24, bitrate: 2900 })), "FLAC · 24-bit · 96 kHz");
  assert.equal(qualityLabel(quality({ codec: "flac", lossless: true, sampleRate: 44100 })), "FLAC · 44.1 kHz");
  assert.equal(qualityLabel(quality({ codec: "mp3", lossless: false, bitrate: 320, sampleRate: 44100 })), "MP3 · 320 kbit/s");
  assert.equal(qualityLabel(quality({ lossless: true })), "Lossless");
  assert.equal(qualityLabel(quality({ bytes: 5 })), null);
  assert.equal(qualityLabel(null), null);
});

test("new sources come after those in the order", () => {
  const sources = [{ id: "new" }, { id: "b" }, { id: "a" }];
  assert.deepEqual(inOrder(sources, ["a", "gone", "b"]).map(({ id }) => id), ["a", "b", "new"]);
  assert.deepEqual(inOrder(sources, null), sources);
});

test("a server from before has no such settings", () => {
  for (const read of [mySources, sourceSettings, sourceStats, songChoice, sourceCompare])
    for (const body of [null, {}, { error: "Not found" }]) assert.equal(read(body), null);
});

test("settings are read, and one odd source doesn't hide the others", () => {
  const demo = { id: "program:demo", name: "Demo", volunteers: 2 };
  const mine = mySources({ mode: null, order: null, mayChoose: true, server: { mode: "best", highest: "cd" }, sources: [demo, { id: "x" }] });
  assert.deepEqual(mine?.sources, [{ ...demo, here: true, stats: null }]);
  assert.equal(mine?.mode, null);
  const admin = sourceSettings({ mode: "order", membersChoose: false, lookMs: 2000, highest: "any", sources: [{ ...demo, on: false, managed: "launcher" }] });
  assert.deepEqual([admin?.sources[0]?.on, admin?.sources[0]?.managed], [false, "launcher"]);
});

test("a song tells who had it", () => {
  const choice = songChoice({ mode: "best", reason: "Demo had the best quality (lossless).", chosenAt: "2026-12-17T10:00:00Z", quality: { codec: "flac", lossless: true },
    offers: [{ source: "program:demo", name: "Demo", answer: "yes", taken: true }, { source: "other", name: "Other", answer: "odd" }, {}] });
  assert.deepEqual(choice?.offers.map(({ name, answer, taken, volunteer }) => [name, answer, taken, volunteer]), [["Demo", "yes", true, false], ["Other", "silent", false, false]]);
});

test("a member's own choice counts where members may choose", () => {
  const mine = (change: object) => mySources({ mode: "best", mayChoose: true, server: { mode: "fastest", highest: "cd" }, sources: [{ id: "a", name: "A" }, { id: "b", name: "B" }], ...change })!;
  assert.deepEqual([choosingNow(mine({})), choosingNow(mine({ mode: null })), choosingNow(mine({ mayChoose: false }))], ["best", "fastest", "fastest"]);
  assert.deepEqual([hasChoice(mine({})), hasChoice(mine({ sources: [{ id: "a", name: "A" }] })), hasChoice(null)], [true, false, false]);
  assert.deepEqual([limitText("any"), limitText("cd")], ["", "This server keeps songs in CD quality at most."]);
});

test("numbers are short, and a failure is never rounded away", () => {
  assert.deepEqual([startLabel(20), startLabel(440), startLabel(9940), startLabel(9960), startLabel(12_300)], ["under 0.1\u00a0s", "0.4\u00a0s", "9.9\u00a0s", "10\u00a0s", "12\u00a0s"].map((text) => text.replace(" s", "\u00a0s")));
  assert.deepEqual([speedLabel(850_000), speedLabel(999_600), speedLabel(4_240_000), speedLabel(31_000_000)], ["850 KB/s", "1.0 MB/s", "4.2 MB/s", "31 MB/s"]);
  assert.deepEqual([successOf({ tried: 0, saved: 0 }), shareLabel(successOf({ tried: 1000, saved: 999 })!), shareLabel(1)], [null, "99%", "100%"]);
  assert.deepEqual([usualQuality({ lossless: 1, bitrate: 900 }), usualQuality({ lossless: 0.7, bitrate: 900 }), usualQuality({ lossless: 0, bitrate: 161.4 }), usualQuality({ lossless: null, bitrate: null })],
    ["Lossless", "Mostly lossless", "About 161 kbit/s", null]);
});

test("a source and an answer are told in one line", () => {
  const stats = { songs: 1200, asked: 9, had: 9, silent: 0, tried: 10, saved: 5, bytes: 0, startMs: 800, speed: null, bitrate: null, lossless: 1, overstated: null };
  assert.equal(sourceLine({ here: true, volunteers: 0, stats }), "Lossless · Answers in 0.8\u00a0s · 50% of downloads worked · 1,200 songs");
  assert.equal(sourceLine({ here: true, volunteers: 0, stats: null }), "Not used yet");
  assert.equal(sourceLine({ here: false, volunteers: 2, stats: null }), "From volunteers’ computers");
  const flac = quality({ codec: "flac", lossless: true, sampleRate: 44100, bitDepth: 16 });
  assert.equal(offerLabel({ answer: "yes", quality: flac, startMs: 1500 }), "FLAC · 16-bit · 44.1 kHz · ready in 1.5\u00a0s");
  assert.equal(offerLabel({ answer: "yes", quality: null, startMs: null }), "Quality unknown");
  assert.equal(offerLabel({ answer: "silent", quality: null, startMs: null }), "Didn’t answer in time");
  assert.deepEqual([offerFrom({ volunteer: true, computer: null }), offerFrom({ volunteer: true, computer: "Ada’s PC" }), offerFrom({ volunteer: false, computer: null })], ["a volunteer’s computer", "Ada’s PC", null]);
});
