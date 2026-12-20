import assert from "node:assert/strict";
import test from "node:test";
import type { PlayerState } from "@/lib/player-protocol";
import { autoplaySeed, CatalogFeed, RadioStation } from "./radio";
import type { SongRowSong } from "./song-row";

const song = (id: string, importable = true): SongRowSong => ({ videoId: id.padEnd(11, "x"), title: id, importable });
const deps = {
  loadArtist: async (id: string) => id === "seed"
    ? { songs: [song("s1"), song("s2"), song("s3")], related: [{ id: "rel", name: "Related" }] }
    : { songs: [song("r1"), song("r2", false)], related: [{ id: "seed", name: "Seed" }, { id: "far", name: "Far" }] },
  loadAllSongs: async () => [],
  random: () => 0.9,
};

test("a radio never repeats a song, skips unimportable ones, and widens to related artists", async () => {
  const station = new RadioStation("seed", deps);
  const first = await station.next(6);
  const again = await station.next(6);
  const ids = [...first, ...again].map((item) => item.videoId);
  assert.equal(new Set(ids).size, ids.length);
  assert.ok(!ids.includes("r2xxxxxxxxx"));
  assert.ok(first.some((item) => item.artistId === "rel"));
});

test("a song radio opens with its seed song and sources songs from their artist", async () => {
  const station = new RadioStation("seed", deps, song("opener"));
  const picks = await station.next(3);
  assert.equal(picks[0]!.title, "opener");
  assert.equal(picks[0]!.artistId, "seed");
  assert.ok(picks.slice(1).every((item) => item.artistId));
});

test("a block made while the radio plays counts at once, except for the artist it started from", async () => {
  const blocks = new Set<string>();
  const by = (id: string, artist: string): SongRowSong => ({ ...song(id), artist });
  const station = new RadioStation("seed", { ...deps, blocked: ({ artist }) => !!artist && blocks.has(artist),
    loadArtist: async (id) => id === "seed" ? { songs: [by("s1", "Seed"), by("s2", "Seed"), by("s3", "Seed")], related: [{ id: "rel", name: "Related" }] }
      : { songs: [by("r1", "Related"), by("r2", "Related"), by("r3", "Related")], related: [] } });
  await station.next(1);
  blocks.add("Related").add("Seed");
  assert.deepEqual([...new Set((await station.next(6)).map((item) => item.artist))], ["Seed"]);
});

test("an exhausted catalog returns fewer songs instead of looping", async () => {
  const station = new RadioStation("seed", { ...deps, loadArtist: async () => ({ songs: [song("only")], related: [] }) });
  assert.equal((await station.next(5)).length, 1);
  assert.equal((await station.next(5)).length, 0);
});

test("an artist feed hands out the rest of the catalog once, skipping what is already queued", async () => {
  const lib = (id: string): SongRowSong => ({ ...song(id), library: { trackId: "00000000-0000-4000-8000-000000000000", stage: "ready", progress: 1 } });
  const feed = new CatalogFeed("seed", async () => [song("a"), song("b"), lib("c"), song("d", false), song("e")], [song("a"), lib("c")], false);
  const first = await feed.next(2);
  assert.deepEqual(first.map((item) => item.title), ["b", "e"]);
  assert.equal((await feed.next(5)).length, 0);
});

test("autoplay follows the last song of any queue that runs out, and stays out of everything else", () => {
  const item = (queueId: string) => ({ id: `id-${queueId}`, queueId, type: "track", title: queueId }) as unknown as PlayerState["queue"][number];
  const queue = [item("1"), item("2"), item("3")];
  const state: PlayerState = { playing: true, time: 0, duration: 1, volume: 100, shuffle: false, repeat: 0, track: queue[1]!, queue, queueTotal: 3, queueOffset: 0 };
  const seed = (change: object = {}, fields: Partial<PlayerState> = {}) =>
    autoplaySeed({ state: { ...state, ...fields }, autoplay: true, blocked: false, smartShuffle: false, run: null, ...change })?.queueId ?? null;
  assert.equal(seed(), "3");
  assert.equal(seed({}, { track: queue[0]! }), null);
  // The rest of a long queue is still on the server.
  assert.equal(seed({}, { queueOffset: 100, queueTotal: 500 }), null);
  assert.equal(seed({}, { queueOffset: 497, queueTotal: 500 }), "3");
  for (const fields of [{ playing: false }, { loading: true }, { transitioning: true }, { repeat: 1 }, { repeat: 2 }, { track: null }]) assert.equal(seed({}, fields), null);
  assert.equal(seed({ autoplay: false }), null);
  assert.equal(seed({ blocked: true }), null);
  assert.equal(seed({ smartShuffle: true }), "3");
  assert.equal(seed({ smartShuffle: true }, { shuffle: true }), null);
  assert.equal(seed({ run: { started: true, loading: false } }), null);
  assert.equal(seed({ run: { started: false, loading: true } }), null);
  assert.equal(seed({ run: { started: false, loading: false } }), "3");
});
