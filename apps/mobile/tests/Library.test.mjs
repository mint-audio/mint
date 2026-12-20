import assert from "node:assert/strict";
import test from "node:test";
import { collectionIdentity } from "@mint/client/playback";
import { addSongs, loadPage, loadPages, mergePages } from "../src/features/library/data.ts";

const song = { id: "song", title: "Echo", artist: "Sol", stage: "ready", durationSec: 123, artworkUrl: "/api/artwork/song" };

test("playlist keeps repeat occurrences", async () => {
  const client = {
    request: async url => ({
      revision: 2, hasMore: url.endsWith("=0"),
      entries: [{ entryId: `entry-${url.at(-1)}`, track: song }],
    }),
  };
  const first = await loadPage(client, "/api/music/collections/list", 0);
  const next = await loadPage(client, "/api/music/collections/list", first.next);
  const { rows } = mergePages([first, next]);
  assert.deepEqual(rows.map(row => row.key), ["entry-0", "entry-1"]);
  assert.equal(rows[0].track.duration, 123000);
  assert.equal(rows[0].track.thumb, song.artworkUrl);
  assert.throws(() => mergePages([first, { ...next, detail: { revision: 3 } }]), /changed/);
});

test("history omits the 101st lookahead play, not repeated songs", async () => {
  const entries = Array.from({ length: 101 }, (_, i) => ({ track: song, event: { id: String(i) } }));
  const page = await loadPage({ request: async () => ({ entries }) }, "/api/music/history", 0);
  assert.equal(page.next, 1);
  assert.equal(page.rows.length, 100);
  assert.equal(page.rows.at(-1).key, "99");
});

test("a whole list loads in order, stops at the asked page and reports a failed page", async () => {
  const asked = [];
  const client = { request: async url => {
    const page = Number(new URL(url, "http://mint").searchParams.get("page"));
    asked.push(page);
    if (client.broken === page) throw new Error("offline");
    return { tracks: [{ ...song, id: `${page}a` }, { ...song, id: `${page}b` }], total: 14, nextPage: page < 6 ? page + 1 : null };
  } };
  const ids = pages => mergePages(pages).rows.map(row => row.key);
  const all = await loadPages(client, "/api/music/likes");
  assert.deepEqual(ids(all), [0, 1, 2, 3, 4, 5, 6].flatMap(n => [`${n}a`, `${n}b`]));
  assert.equal(mergePages(all).next, null);
  assert.deepEqual(asked, [0, 1, 2, 3, 4, 5, 6]);
  const some = await loadPages(client, "/api/music/likes", 1, 2);
  assert.deepEqual(ids(some), ["1a", "1b", "2a", "2b"]);
  assert.equal(mergePages(some).next, 3);
  client.broken = 5;
  await assert.rejects(loadPages(client, "/api/music/likes"), /offline/);
});

test("adding a song uses the newest revision, retries one conflict and never a lost reply", async () => {
  let revision = 4, failures = [];
  const sent = [];
  const client = { request: async (url, method = "GET", body) => {
    if (method === "GET") return { revision: revision++ };
    sent.push(body);
    const failure = failures.shift();
    if (failure) throw failure;
  } };
  const conflict = () => Object.assign(new Error("changed"), { status: 409 });
  failures = [conflict()];
  await addSongs(client, "list", ["song"]);
  assert.deepEqual(sent.map(body => [body.action, body.revision, body.trackIds]), [["append", 4, ["song"]], ["append", 5, ["song"]]]);
  sent.length = 0;
  failures = [conflict(), conflict()];
  await assert.rejects(addSongs(client, "list", ["song"]), /changed/);
  assert.equal(sent.length, 2);
  sent.length = 0;
  failures = [new Error("timeout")];
  await assert.rejects(addSongs(client, "list", ["song"]), /timeout/);
  assert.equal(sent.length, 1);
});

test("songs of playlists and likes lead to their artist and album", async () => {
  const load = async track => (await loadPage({ request: async () => ({ tracks: [track], nextPage: null }) }, "/api/music/likes", 0)).rows[0].track;
  const guests = await load({ ...song, artist: "Sol, Luna & Mar", album: "Tides" });
  assert.deepEqual(collectionIdentity(guests.artistId), { artist: "Sol" });
  assert.deepEqual(collectionIdentity(guests.albumId), { artist: "Sol, Luna & Mar", album: "Tides" });
  const single = await load({ ...song, album: null });
  assert.ok(single.artistId);
  assert.equal(single.albumId, undefined);
});
