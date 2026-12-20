import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { queuePageSchema } from "../src/index";
import { trackInfoSchema, trackViewSchema } from "../src/music";

const deviceId = "12345678-1234-4234-8234-123456789012";
test("track responses do not require retired Sonic fields", () => {
  const identity = { id: deviceId, title: "Song", artist: "Artist", album: null, year: null };
  assert.equal(trackViewSchema.safeParse({ ...identity, durationSec: null, stage: "ready", progress: 1,
    detail: null, source: null, artworkUrl: "", youtubeVideoId: null, updatedAt: "2026-01-01" }).success, true);
  assert.equal(trackInfoSchema.safeParse({ track: { ...identity, source: null, codec: null, existingCodec: null,
    duration: null, existingDuration: null, bytes: null, createdAt: "2026-01-01",
    musicbrainzRecordingId: null, musicbrainzReleaseGroupId: null } }).success, true);
});
test("shared queue pages preserve bounded occurrence identities", () => {
  const context = { id: deviceId, total: 1000000, revision: 1, offset: 0, position: 0, shuffle: true };
  const item = { id: deviceId, title: "Example", type: "track", queueId: deviceId };
  assert.equal(queuePageSchema.safeParse({ context, items: [item] }).success, true);
  assert.equal(queuePageSchema.safeParse({ context, items: Array(101).fill(item) }).success, false);
});
test("client exports contain no server dependencies", () => {
  const directory = new URL("../src/", import.meta.url);
  for (const file of readdirSync(directory)) {
    const source = readFileSync(new URL(file, directory), "utf8");
    assert.doesNotMatch(source, /from\s+["'](?:@mint\/core|node:|next|drizzle-orm|ioredis|pg|server-only)/);
  }
});
