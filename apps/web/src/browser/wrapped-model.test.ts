import assert from "node:assert/strict";
import test from "node:test";
import { buildSlides, freshWrapped, localHours, personality, recapName, recapSlide, recapStats, shareText, type WrappedReport } from "@mint/client/wrapped";

const id = "00000000-0000-4000-8000-000000000001";
const hours = (peak: number) => Array.from({ length: 24 }, (_, hour) => (hour === peak ? 60 : 0));
const report = (overrides: Partial<WrappedReport> = {}): WrappedReport => ({
  year: 2026, window: { from: "2026-01-01", through: "2026-11-15" }, minutes: 1200, plays: 300, tracks: 90, artists: 40,
  topSongs: [{ trackId: id, title: "Song", artist: "Artist", album: null, plays: 20, minutes: 70 }],
  topArtists: [{ name: "Artist", plays: 50, minutes: 200, trackId: id }], topAlbums: [],
  hours: hours(23), busiestDay: { date: "2026-03-04", minutes: 180 }, topMonth: { month: 3, minutes: 400 },
  activeDays: 100, streak: 9, newArtists: 12, hadHistoryBefore: true, firstPlay: null, listenerRank: null, ...overrides,
});

test("hours shift into the viewer's timezone", () => {
  assert.equal(localHours(hours(23), 300)[18], 60);
  assert.equal(personality(hours(23), 0).name, "Night Owl");
  assert.equal(personality(hours(23), 300).name, "Golden Hour Listener");
});

test("conditional slides appear only when meaningful", () => {
  const ids = (value: WrappedReport) => buildSlides(value, 0).map((slide) => slide.id);
  assert.ok(ids(report()).includes("discovery"));
  assert.ok(!ids(report({ hadHistoryBefore: false })).includes("discovery"));
  assert.ok(!ids(report({ listenerRank: { rank: 1, listeners: 2 } })).includes("rank"));
  assert.ok(ids(report({ listenerRank: { rank: 3, listeners: 40 } })).includes("rank"));
  assert.equal(ids(report()).at(-1), "summary");
});

test("every slide has a song behind it", () => {
  const slides = buildSlides(report(), 0);
  assert.ok(slides.every((slide) => slide.audio === id));
});

test("a month is named, counted and shared as one", () => {
  const month = report({ year: 2026, window: { from: "2026-12-01", through: "2026-12-09" }, tracks: 1, artists: 1 });
  assert.equal(recapName(month, "month"), "December");
  assert.equal(recapName(month, "year"), "2026");
  assert.deepEqual(recapStats(month).map(({ value, label }) => `${value} ${label}`), ["1,200 minutes", "1 song", "1 artist"]);
  assert.equal(recapSlide(month, "month").kicker, "My December on Mint");
  assert.match(shareText(month, "December"), /^My December on Mint: 1,200 minutes/);
  // Everything blocked: there is listening, but nothing to praise.
  assert.equal(recapSlide(report({ topSongs: [], topArtists: [] })).art, undefined);
});

test("Home mentions Wrapped for two months", () => {
  assert.ok(freshWrapped({ deliveredAt: "2026-12-02T00:00:00Z" }, Date.parse("2027-01-20")));
  assert.ok(!freshWrapped({ deliveredAt: "2026-12-02T00:00:00Z" }, Date.parse("2027-03-01")));
});
