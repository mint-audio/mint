import assert from "node:assert/strict";
import test from "node:test";
import { artistRadio, homeSong, providerSong } from "../src/features/discover/data.ts";

const row = {
  title: "Fictional track", provider_id: "0123456789a", music_video_type: "MUSIC_VIDEO_TYPE_ATV",
  duration_seconds: 170, artist_ids: ["UC1234567890123456789012"],
};

test("catalog songs keep their duration and home songs keep their library artist", () => {
  assert.equal(providerSong(row, { query: "test" }).duration, 170000);
  assert.equal(providerSong({ ...row, explicit: true }, { query: "test" }).explicit, true);
  assert.equal(homeSong({ trackId: "local", durationMs: 100, libraryArtistId: "ar_local" }).artistId, "ar_local");
});

test("only eligible search rows offer requests and chart contexts keep their video id", () => {
  const query = { query: "test" };
  assert.deepEqual(providerSong(row, query).context, query);
  assert.equal(providerSong({ ...row, importable: false }, query).context, undefined);
  assert.equal(providerSong({ ...row, duration_seconds: 3601 }, query).context, undefined);
  const chart = providerSong({ ...row, video_id: "abcdefghijk" }, { chartId: "us" });
  assert.equal(chart.videoId, "abcdefghijk");
  assert.deepEqual(chart.context, { chartId: "us" });
});

test("artist radio de-duplicates across related artists without acquiring songs", async () => {
  const client = { read: () => undefined, request: async (path, method) => {
    assert.equal(method, undefined);
    assert.match(path, /\/artist\/UC(Seed|Related)$/);
    return { items: [
      { ...row, video_id: row.provider_id, kind: "song" },
      { title: "Related", kind: "artist", provider_id: "UCRelated" },
    ] };
  } };
  const mix = await artistRadio(client, "UCSeed");
  assert.equal(mix.songs.length, 1);
  assert.deepEqual(mix.songs[0].context, { artistId: "UCSeed" });
  const blocking = { request: async path => { assert.match(path, /UCSeed$/); return client.request(path); }, read: () => ({ excludedArtists: ["related"] }) };
  assert.equal((await artistRadio(blocking, "UCSeed")).songs.length, 1);
});
