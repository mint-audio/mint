import assert from "node:assert/strict";
import test from "node:test";
import type { RecordingSearchItem } from "@mint/client";
import type { PlayerItem } from "../src/lib/player-protocol";
import { fetchRecordingSearch, recordingsOutsideTop, searchResponseIsCurrent, topSearchResult, uniqueCatalogAlbums, uniqueCatalogSongs,
  uniqueExternalResults } from "../src/lib/unified-search";

test("a briefly busy catalog is retried after its hint instead of surfacing a song failure", async () => {
  const busy = { items: [], catalog: { status: "unavailable", retryAfterSeconds: 1 } };
  const ok = { items: [{ id: "r" }], catalog: { status: "ok" } };
  const replies = [busy, busy, ok];
  const waits: number[] = [];
  const fetcher = (async () => Response.json(replies.shift())) as typeof fetch;
  const body = await fetchRecordingSearch("/api/music/search?q=ab", new AbortController().signal, fetcher, async (ms) => { waits.push(ms); });
  assert.deepEqual(body, ok);
  assert.deepEqual(waits, [1000, 1000]);
});

test("persistent or slow-to-recover outages are returned for the UI to report, with bounded retries", async () => {
  let calls = 0;
  const fetcher = (async () => { calls++; return Response.json({ items: [], catalog: { status: "unavailable", retryAfterSeconds: calls === 1 ? 1 : 30 } }); }) as typeof fetch;
  const body = await fetchRecordingSearch("/x", new AbortController().signal, fetcher, async () => {});
  assert.equal(body.catalog.status, "unavailable");
  assert.equal(calls, 2);
});

const localTrack = (overrides: Partial<PlayerItem> = {}): PlayerItem => ({
  id: "local-track",
  title: "Cafe Lights",
  type: "track",
  artist: "The Paper Moons",
  album: "Rooms in Blue",
  duration: 180_000,
  ...overrides,
});

const recording = (id: string, overrides: Partial<RecordingSearchItem> = {}): RecordingSearchItem => ({
  id,
  title: "Cafe Lights",
  artist: "The Paper Moons",
  album: "Rooms in Blue",
  durationSec: 180,
  token: "fixture-token",
  existing: null,
  ...overrides,
});

test("external results are suppressed only for a confidently matching local recording", () => {
  const results = uniqueExternalResults([localTrack({ title: "Café—Lights" })], [
    recording("same", { title: "Cafe Lights" }),
    recording("different-edition", { album: "Rooms in Blue (Deluxe)" }),
    recording("different-duration", { durationSec: 184 }),
    recording("unknown-duration", { durationSec: null }),
    recording("unknown-album", { album: null }),
    recording("different-artist", { artist: "Another Artist" }),
  ]);

  assert.deepEqual(results.map((item) => item.id), [
    "different-edition",
    "different-duration",
    "unknown-duration",
    "different-artist",
  ]);
});

test("records without a matching local track remain visible", () => {
  const nonTrack: PlayerItem = { id: "artist", title: "Cafe Lights", type: "artist", artist: "The Paper Moons" };
  assert.deepEqual(uniqueExternalResults([nonTrack], [recording("external")]).map((item) => item.id), ["external"]);
});

test("catalog-only song and album results collapse provider duplicates and local copies", () => {
  const songs = [
    { key: "deezer:1", source: "deezer", title: "Café Lights", artist: "The Paper Moons", album: "Rooms in Blue" },
    { key: "ytmusic:1", source: "ytmusic", title: "Cafe Lights", artist: "The Paper Moons", album: "Rooms in Blue" },
    { key: "deezer:other-album", source: "deezer", title: "Cafe Lights", artist: "The Paper Moons", album: "Live Sessions" },
    { key: "deezer:2", source: "deezer", title: "New Signal", artist: "The Paper Moons", album: null },
  ].map((song) => ({ ...song, id: song.key, token: "fixture-token", existing: null, durationSec: null }));
  assert.deepEqual(uniqueCatalogSongs([localTrack()], songs), [songs[2], songs[3]]);

  const albums = [
    { id: "deezer-album", title: "Rooms in Blue", artist: "The Paper Moons" },
    { id: "ytmusic-album", title: "Rooms in Blue", artist: "The Paper Moons" },
    { id: "other-album", title: "New Signals", artist: "The Paper Moons" },
  ];
  const localAlbum: PlayerItem = { id: "local-album", type: "album", title: "New Signals", artist: "The Paper Moons" };
  assert.deepEqual(uniqueCatalogAlbums([localAlbum], albums), [albums[0]]);
});

test("a linked library recording wins even when catalog release or duration metadata differs", () => {
  const linked = recording("linked", { album: "A compilation", durationSec: null,
    existing: { id: "local-track", recordingId: "linked", stage: "ready", error: null, detail: null, playable: true } });
  assert.deepEqual(uniqueExternalResults([localTrack()], [linked]), []);
  assert.equal(uniqueExternalResults([localTrack()], [{ ...linked, title: "Cafe Lights (Live)" }]).length, 1);
  assert.equal(uniqueExternalResults([localTrack()], [{ ...linked, durationSec: 240 }]).length, 1);
  assert.equal(uniqueExternalResults([localTrack()], [{ ...recording("linked"),
    existing: { ...linked.existing!, recordingId: "another-recording" } }]).length, 1);
});

test("repeated catalog IDs prefer the playable entry without collapsing distinct recording IDs", () => {
  const missing = recording("same", { durationSec: null });
  const playable = recording("same", { durationSec: null,
    existing: { id: "local-track", recordingId: "same", stage: "ready", error: null, detail: null, playable: true } });
  assert.deepEqual(uniqueExternalResults([], [missing, playable, recording("another", { durationSec: null })]),
    [playable, recording("another", { durationSec: null })]);
});

test("stale or cancelled search responses are rejected", () => {
  assert.equal(searchResponseIsCurrent("quiet orbit", "quiet orbit", false), true);
  assert.equal(searchResponseIsCurrent("quiet orbit", "late windows", false), false);
  assert.equal(searchResponseIsCurrent("quiet orbit", "quiet orbit", true), false);
});

test("top result follows title relevance rather than always preferring an artist", () => {
  const artist: PlayerItem = { id: "artist", type: "artist", title: "The Paper Moons" };
  const album: PlayerItem = { id: "album", type: "album", title: "Rooms in Blue", artist: artist.title };
  const song = localTrack();
  assert.equal(topSearchResult("café lights", [artist, album, localTrack({ id: "other", title: "Cafe Lights (Live)" }), song]), song);
  assert.equal(topSearchResult("the paper moons", [song, album, artist]), artist);
  assert.equal(topSearchResult("rooms in blue", [song, artist, album]), album);
  assert.equal(topSearchResult("lights cafe", [artist, album, song]), song);
  assert.equal(topSearchResult("", [song, artist]), null);
  assert.equal(topSearchResult("no results", []), null);
});

test("an exact wider-catalog song outranks library metadata matches but tied library songs win", () => {
  const library = { type: "track" as const, title: "Night Drive", artist: "Quiet Orbit", source: "library" };
  const artist = { type: "artist" as const, title: "Quiet Orbit Ensemble", source: "library" };
  const external = { type: "track" as const, title: "Quiet Orbit", artist: "The Paper Moons", source: "recording" };
  assert.equal(topSearchResult("quiet orbit", [artist, library, external]), external);
  const playable = { ...external, source: "library" };
  assert.equal(topSearchResult("quiet orbit", [playable, external]), playable);
});

test("returned recordings stay in More songs until the external top is rendered", () => {
  const featured = recording("featured"), other = recording("other");
  const returned = [featured, other];
  assert.deepEqual(recordingsOutsideTop(returned, featured, false), returned);
  assert.deepEqual(recordingsOutsideTop(returned, featured, true), [other]);
  assert.deepEqual(recordingsOutsideTop([featured], featured, false), [featured]);
  assert.deepEqual(recordingsOutsideTop([featured], featured, true), []);
  assert.deepEqual(recordingsOutsideTop(returned, null, true), returned);
});
