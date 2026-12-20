import { test } from "node:test";
import assert from "node:assert/strict";
import { carChoice, carMoved, carPlace, carRows, carSearch, carState } from "../src/features/car/library.ts";

const song = (id, stage = "ready") => ({ id, title: id.toUpperCase(), artist: "Test", album: null, durationSec: 90, artworkUrl: `/api/artwork/${id}`, stage });
const list = (id, title, pinned = false) => ({ id, title, pinned, artworkUrl: null });
const station = (id, total, saved = false) => ({ id, kind: "station", title: id, subtitle: "", total, saved, cover: {}, artworkUrl: null });

function setup(answers = {}) {
  const asked = [];
  const client = {
    read: key => key === "downloads" ? [{ id: "d", title: "D", artist: "Test" }] : undefined,
    url: path => path ? `https://example.invalid${path}` : "",
    async request(path) {
      asked.push(path);
      const found = Object.keys(answers).find(key => path.startsWith(key));
      if (!found) throw new Error("Offline");
      return answers[found];
    },
  };
  return { client, asked };
}

test("a tapped song plays its list from there, and Shuffle plays all of it", async () => {
  const likes = { tracks: [song("a"), song("b", "downloading"), song("c")], nextPage: null };
  const { client } = setup({ "/api/music/likes": likes });
  const rows = await carRows(client, "liked");
  assert.deepEqual(rows.map(row => row.id), ["liked/*shuffle", "liked/0/a", "liked/1/c"]);
  assert.equal(rows[2].art, "https://example.invalid/api/artwork/c");
  const choice = await carChoice(client, rows[2].id);
  assert.deepEqual([choice.tracks.map(track => track.id), choice.index, choice.shuffle], [["a", "c"], 1, false]);
  const { tracks, ...all } = await carChoice(client, rows[0].id);
  assert.equal(tracks.length, 2);
  assert.deepEqual(all, { index: 0, shuffle: true });
  likes.tracks = [song("new"), song("a"), song("c")];
  assert.equal((await carChoice(client, rows[2].id)).index, 2);
  likes.tracks = [song("new")];
  assert.deepEqual((await carChoice(client, rows[2].id)).tracks, []);
});

test("a long list shows its first page, plays further, and still plays that page without a connection", async () => {
  const answers = {
    "/api/music/likes?page=0": { tracks: [song("a"), song("b")], nextPage: 1 },
    "/api/music/likes?page=1": { tracks: [song("c")], nextPage: null },
  };
  const { client, asked } = setup(answers);
  assert.equal((await carRows(client, "liked")).length, 3);
  assert.equal(asked.length, 1);
  assert.deepEqual((await carChoice(client, "liked/1/b")).tracks.map(track => track.id), ["a", "b", "c"]);
  delete answers["/api/music/likes?page=1"];
  assert.equal((await carChoice(client, "liked/1/b")).tracks.length, 2);
});

test("stations list only what can play, saved ones first, and never add songs", async () => {
  const { client, asked } = setup({
    "/api/music/stations/rock": { songs: [
      { title: "In", artist: "Test", library: { trackId: "in", stage: "ready" } },
      { title: "Out", artist: "Test", library: null, importable: true, videoId: "x" },
    ] },
    "/api/music/stations": { stations: [station("empty", 0), station("chart", null), station("pop", 4), station("rock", 9, true)] },
  });
  assert.deepEqual((await carRows(client, "stations")).map(row => row.id), ["station:rock", "station:pop"]);
  const rock = await carChoice(client, "station:rock");
  assert.deepEqual([rock.tracks.map(track => track.id), rock.index], [["in"], 0]);
  assert.deepEqual(asked, ["/api/music/stations", "/api/music/stations/rock"]);
});

test("downloads work without a connection", async () => {
  const { client, asked } = setup();
  assert.deepEqual((await carRows(client, "downloads")).map(row => row.id), ["downloads/0/d"]);
  assert.equal(asked.length, 0);
  await assert.rejects(carRows(client, "playlists"), /Offline/);
});

test("a spoken name plays that playlist before it searches songs", async () => {
  const { client, asked } = setup({
    "/api/music/collections/gym": { entries: [{ entryId: "1", track: song("lift") }], hasMore: false },
    "/api/music/collections": { collections: [list("x", "Other"), list("gym", "Gym", true)] },
    "/api/player/catalog": { items: [{ id: "found" }] },
  });
  assert.deepEqual((await carSearch(client, "gym playlist")).map(track => track.id), ["lift"]);
  assert.deepEqual((await carSearch(client, "rain & sun")).map(track => track.id), ["found"]);
  assert.match(asked.at(-1), /q=rain%20%26%20sun&type=track/);
});

test("the car sees a short queue and finds its rows again", () => {
  const queue = Array.from({ length: 100 }, (_, i) => ({ id: `t${i}`, title: "T", artist: "Test", duration: 1000, order: i }));
  const state = { queue, index: 50, playing: true, loading: false, position: 3, duration: 1.5, speed: 1 };
  const shown = carState(state, () => "");
  assert.equal(shown.queue.length, 31);
  assert.equal(shown.queue[shown.index].uid, "50:t50");
  assert.equal(shown.queue[shown.index].duration, 1.5);
  assert.equal(carPlace(state, "52:t52"), 52);
  assert.equal(carPlace({ ...state, queue: queue.slice(2) }, "52:t52"), 50);
  assert.equal(carPlace(state, "52:gone"), -1);
});

test("steady playback sends nothing; a seek, a pause or a new song does", () => {
  const state = { queue: [], index: 0, playing: true, loading: false, position: 10, duration: 90, speed: 1 };
  const last = { state, at: 1000 };
  assert.equal(carMoved(undefined, state, 0), true);
  assert.equal(carMoved(last, { ...state, position: 40.5 }, 31000), false);
  assert.equal(carMoved(last, { ...state, position: 70 }, 31000), true);
  assert.equal(carMoved(last, { ...state, playing: false }, 1100), true);
  assert.equal(carMoved(last, { ...state, index: 1 }, 1100), true);
});
