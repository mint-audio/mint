import assert from "node:assert/strict";
import test from "node:test";
import type { PlayerItem } from "../lib/player-protocol";
import { ImportStore, songStatus, type ImportSong } from "./import-store";

const trackA = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const trackB = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const songA: ImportSong = { videoId: "AAAAAAAAAAA", title: "First", importable: true };
const songB: ImportSong = { videoId: "BBBBBBBBBBB", title: "Second", importable: true };
const item = (id: string): PlayerItem => ({ id, type: "track", title: id === trackA ? "First" : "Second" });

/** A fake backend: each status poll advances a track through `stages`; ready tracks become player items. */
function backend(stages: Record<string, string[]>, admit: Record<string, string> = { AAAAAAAAAAA: trackA, BBBBBBBBBBB: trackB }) {
  const calls: { method: string; url: string; body?: unknown }[] = [];
  const polls = new Map<string, number>();
  const fetcher: typeof fetch = async (input, init) => {
    const url = String(input), method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(String(init.body)) as Record<string, unknown> : undefined;
    calls.push({ method, url, body });
    if (url === "/api/music/acquisition/cobalt") {
      const trackId = admit[String(body?.videoId)];
      return trackId ? Response.json({ trackId, stage: (stages[trackId] ?? ["ready"])[0] === "ready" ? "ready" : "queued", needsQueue: false })
        : Response.json({ error: "Not verified." }, { status: 422 });
    }
    if (url === "/api/music/acquisition/cobalt/album") {
      return Response.json({ albumId: body?.albumId, tracks: [...Object.entries(admit).map(([videoId, trackId]) => ({ videoId, trackId, stage: "queued", error: null })),
        { videoId: "DDDDDDDDDDD", trackId: null, stage: null, error: "No verified duration." }] });
    }
    const status = /^\/api\/music\/acquisition\/cobalt\/(.+)$/.exec(url);
    if (status) {
      const trackId = status[1]!, list = stages[trackId] ?? ["ready"], count = polls.get(trackId) ?? 0;
      polls.set(trackId, count + 1);
      const stage = list[Math.min(count, list.length - 1)]!;
      return Response.json({ trackId, stage, progress: stage === "downloading" ? 0.5 : 0, error: stage === "failed" ? "No audio." : null, detail: null });
    }
    if (url === "/api/player/items") {
      const ids = (body?.ids as string[]).filter((id) => {
        const list = stages[id] ?? ["ready"];
        return ["ready", "analyzing"].includes(list[Math.min((polls.get(id) ?? 1) - 1, list.length - 1)]!);
      });
      return Response.json({ items: ids.map(item) });
    }
    return new Response(null, { status: 404 });
  };
  return { fetcher, calls };
}

function harness(stages: Record<string, string[]>, admit?: Record<string, string>) {
  const { fetcher, calls } = backend(stages, admit);
  const played: string[][] = [], appended: string[][] = [], failures: string[] = [];
  const store = new ImportStore({
    fetcher, sleep: async () => {}, pollMs: 1,
    play: (items) => played.push(items.map((entry) => entry.id)),
    append: (items) => appended.push(items.map((entry) => entry.id)),
    onFailure: (title, message) => failures.push(`${title}: ${message}`),
  });
  return { store, calls, played, appended, failures };
}

async function idle(store: ImportStore) {
  for (let index = 0; index < 20; index++) {
    await new Promise((resolve) => setImmediate(resolve));
    await store.settled();
  }
}

test("song status covers every row state", () => {
  assert.equal(songStatus({ importable: false }), "unavailable");
  assert.equal(songStatus({ importable: true }), "idle");
  const base = { trackId: trackA, progress: 0, error: null, playable: null };
  assert.equal(songStatus({ importable: false }, { ...base, stage: "downloading" }), "importing");
  assert.equal(songStatus({ importable: true }, { ...base, stage: "analyzing" }), "preparing");
  assert.equal(songStatus({ importable: true }, { ...base, stage: "failed" }), "failed");
  assert.equal(songStatus({ importable: true }, { ...base, stage: "ready", playable: item(trackA) }), "ready");
});

test("playing a song that isn't in the library adds it and starts playback once it's ready", async () => {
  const { store, calls, played } = harness({ [trackA]: ["downloading", "downloading", "ready"] });
  store.play([songA], 0, { artistId: "UC_fixture_artist_id_000" });
  assert.equal(store.getSnapshot().pendingPlay, songA.videoId);
  assert.equal(store.getSnapshot().pending, true);
  await idle(store);
  assert.equal(store.getSnapshot().pending, false);
  assert.deepEqual(calls[0], { method: "POST", url: "/api/music/acquisition/cobalt", body: { artistId: "UC_fixture_artist_id_000", videoId: songA.videoId } });
  assert.deepEqual(played, [[trackA]]);
  assert.equal(store.getSnapshot().pendingPlay, null);
  assert.equal(store.getSnapshot().active, 0);
  assert.equal(songStatus(songA, store.getSnapshot().entries[songA.videoId!]), "ready");
});

test("playing something else meanwhile finishes the import without taking over playback", async () => {
  const { store, played } = harness({ [trackA]: ["downloading", "ready"] });
  store.play([songA], 0, { query: "first" });
  store.playerTrackChanged("someone-else");
  await idle(store);
  assert.deepEqual(played, []);
  assert.equal(songStatus(songA, store.getSnapshot().entries[songA.videoId!]), "ready");
});

test("a song ending on its own doesn't cancel a pending play", async () => {
  const { store, played } = harness({ [trackA]: ["downloading", "ready"] });
  store.play([songA], 0, { query: "first" });
  store.playerTrackChanged("next-in-old-queue", true);
  await idle(store);
  assert.deepEqual(played, [[trackA]]);
});

test("in a Jam, other people's songs don't stop what was pressed, and a guest's press is one song", async () => {
  const stages = { [trackA]: ["downloading", "ready"], [trackB]: ["downloading", "downloading", "downloading", "ready"] };
  const jam = harness(stages);
  jam.store.playSet([songA, songB], { chartId: "us" });
  jam.store.playerTrackChanged("someone-else", false, true);
  await idle(jam.store);
  assert.deepEqual([jam.played, jam.appended], [[[trackA]], [[trackB]]]);
  const guest = harness(stages);
  guest.store.connect({ play: (items) => guest.played.push(items.map((entry) => entry.id)), append: () => assert.fail(), single: () => true });
  guest.store.seed([{ ...songB, library: { trackId: trackB, stage: "ready", progress: 1 } }]);
  guest.store.play([songA, songB], 0, { query: "q" });
  await idle(guest.store);
  assert.deepEqual(guest.played, [[trackA]]);
});

test("joining someone's Jam keeps the songs still on their way out of it", async () => {
  const { store, played, appended } = harness({ [trackA]: ["ready"], [trackB]: ["downloading", "downloading", "ready"] });
  store.connect({ play: (items) => { played.push(items.map((item) => item.id)); store.stop(); }, append: () => assert.fail() });
  store.playSet([songA, songB], { chartId: "us" });
  await idle(store);
  assert.deepEqual([played, appended], [[[trackA]], []]);
  assert.equal(songStatus(songB, store.getSnapshot().entries[songB.videoId!]), "ready");
});

test("adding without playing never starts playback", async () => {
  const { store, played } = harness({ [trackA]: ["ready"] });
  await store.add(songA, { query: "first" });
  await idle(store);
  assert.deepEqual(played, []);
  assert.equal(songStatus(songA, store.getSnapshot().entries[songA.videoId!]), "ready");
});

test("album play starts with track 1 and queues later tracks in order as they become ready", async () => {
  const { store, calls, played, appended } = harness({ [trackA]: ["downloading", "ready"], [trackB]: ["downloading", "downloading", "downloading", "ready"] });
  store.playAlbum("MPREb_fixture", [songA, songB]);
  await idle(store);
  assert.deepEqual(calls[0], { method: "POST", url: "/api/music/acquisition/cobalt/album", body: { albumId: "MPREb_fixture" } });
  assert.deepEqual(played, [[trackA]]);
  assert.deepEqual(appended, [[trackB]]);
});

test("set play admits every song in the listing and queues them in order", async () => {
  const { store, calls, played, appended } = harness({ [trackA]: ["downloading", "ready"], [trackB]: ["downloading", "downloading", "ready"] });
  store.playSet([songA, songB], { chartId: "us" });
  await idle(store);
  const admissions = calls.filter(({ method, url }) => method === "POST" && url === "/api/music/acquisition/cobalt");
  assert.deepEqual(admissions.map(({ body }) => body), [{ chartId: "us", videoId: songA.videoId }, { chartId: "us", videoId: songB.videoId }]);
  assert.deepEqual(played, [[trackA]]);
  assert.deepEqual(appended, [[trackB]]);
});

test("pressing a song in a station keeps the next three coming as playback moves on", async () => {
  const letters = ["A", "B", "C", "D", "E", "F", "G"];
  const id = (letter: string) => `${letter.toLowerCase().repeat(8)}-aaaa-4aaa-8aaa-aaaaaaaaaaaa`;
  const songs = letters.map((letter): ImportSong => ({ videoId: letter.repeat(11), title: letter, importable: true }));
  const { store, calls, played, appended } = harness({}, Object.fromEntries(letters.map((letter) => [letter.repeat(11), id(letter)])));
  const asked = () => calls.filter(({ url }) => url === "/api/music/acquisition/cobalt").map(({ body }) => body as { videoId: string; background?: boolean });
  store.play(songs, 0, { query: "q" }, true);
  await idle(store);
  assert.deepEqual(asked().map(({ videoId, background }) => `${videoId[0]}${background ? " later" : ""}`), ["A", "B later", "C later", "D later"]);
  assert.deepEqual([...played.flat(), ...appended.flat()], ["A", "B", "C", "D"].map(id));
  store.playerTrackChanged(id("A"));
  await idle(store);
  assert.equal(asked().length, 4);
  store.playerTrackChanged(id("C"));
  await idle(store);
  assert.deepEqual(asked().slice(4).map(({ videoId }) => videoId[0]), ["E", "F"]);
  assert.deepEqual(appended.flat().slice(-2), [id("E"), id("F")]);
  // Choosing something else ends it.
  store.playerTrackChanged(trackB);
  store.playerTrackChanged(id("F"));
  await idle(store);
  assert.equal(asked().length, 6);
});

test("a song fetched ahead jumps the queue once it is up next", async () => {
  const { store, calls } = harness({ [trackA]: ["ready"], [trackB]: ["queued", "queued", "queued", "queued", "ready"] });
  store.play([songA, songB], 0, { query: "q" }, true);
  await idle(store);
  const hurried = calls.filter(({ url }) => url.endsWith("/prioritize")).map(({ url }) => url);
  assert.equal(hurried.filter((url) => url.includes(trackB)).length, 1);
});

test("album songs the server refuses are dimmed without a toast", async () => {
  const { store, failures } = harness({});
  const refused = { videoId: "DDDDDDDDDDD", title: "No duration", importable: true };
  await store.addAlbum("MPREb_fixture", [songA, refused]);
  await idle(store);
  assert.equal(songStatus(refused, store.getSnapshot().entries[refused.videoId]), "unavailable");
  assert.equal(songStatus(songA, store.getSnapshot().entries[songA.videoId!]), "ready");
  assert.deepEqual(failures, []);
});

test("an album's library tracks come back in order, without the songs Mint can't have", async () => {
  const { store } = harness({});
  const refused = { videoId: "DDDDDDDDDDD", title: "No duration", importable: true };
  assert.deepEqual(await store.albumTracks("MPREb_fixture", [refused, songA]), [trackA]);
  await assert.rejects(store.albumTracks("MPREb_fixture", [refused]), /couldn’t be added/);
});

test("listed library state is display-only until the member plays it, which always admits first", async () => {
  const { store, calls, played } = harness({});
  store.seed([{ ...songA, library: { trackId: trackA, stage: "ready", progress: 1 } }]);
  await idle(store);
  assert.equal(calls.length, 0, "another member's import is neither polled nor hydrated");
  assert.equal(songStatus(songA, store.getSnapshot().entries[songA.videoId!]), "preparing");
  assert.equal(store.getSnapshot().active, 0);
  store.play([songA], 0, { albumId: "MPREb_fixture" });
  await idle(store);
  assert.deepEqual(calls.map(({ method, url }) => `${method} ${url}`), ["POST /api/music/acquisition/cobalt", "POST /api/player/items", "POST /api/music/acquisition/cobalt/aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa/prioritize"]);
  assert.deepEqual(calls[0]?.body, { albumId: "MPREb_fixture", videoId: songA.videoId });
  assert.deepEqual(played, [[trackA]]);
  assert.equal(songStatus(songA, store.getSnapshot().entries[songA.videoId!]), "ready");
});

test("a song Mint can’t get is dimmed and mentioned once", async () => {
  const { store, failures } = harness({ [trackB]: ["failed"] }, { BBBBBBBBBBB: trackB });

  await store.add(songB, { query: "second" });
  await idle(store);
  assert.equal(songStatus(songB, store.getSnapshot().entries[songB.videoId!]), "unavailable");
  assert.deepEqual(failures, ["Second: “Second” isn’t available."]);
});

test("rejected imports fail the row and cancel the pending play", async () => {
  const { store, played, failures } = harness({}, {});
  store.play([songA], 0, { query: "first" });
  await idle(store);
  assert.deepEqual(played, []);
  assert.equal(store.getSnapshot().pendingPlay, null);
  assert.deepEqual(failures, ["First: Not verified."]);
});

test("unavailable songs can't be played or added", async () => {
  const { store, calls } = harness({});
  const song = { videoId: "CCCCCCCCCCC", title: "Video", importable: false };
  store.play([song], 0, { query: "video" });
  await store.add(song, { query: "video" });
  assert.equal(calls.length, 0);
});

test("disposing stops polling", async () => {
  const { store, calls } = harness({ [trackA]: Array(100).fill("downloading") });
  await store.add(songA, { query: "first" });
  store.dispose();
  await idle(store);
  const count = calls.length;
  await idle(store);
  assert.equal(calls.length, count);
  assert.ok(count < 10);
});

test("ensureTrack resolves with the library track as soon as the song is added, before it's ready", async () => {
  const { store, played } = harness({ [trackA]: ["downloading", "downloading", "ready"] });
  const trackId = await store.ensureTrack(songA, { query: "first" });
  assert.equal(trackId, trackA);
  assert.notEqual(songStatus(songA, store.getSnapshot().entries[songA.videoId!]), "ready");
  await idle(store);
  assert.deepEqual(played, []);
});

test("ensurePlayable waits until the song can be queued", async () => {
  const { store } = harness({ [trackA]: ["downloading", "ready"] });
  const playable = await store.ensurePlayable(songA, { query: "first" });
  assert.equal(playable.id, trackA);
});

test("ensure rejects songs that can't be added", async () => {
  const { store } = harness({}, {});
  await assert.rejects(store.ensureTrack(songA, { query: "first" }));
  await assert.rejects(store.ensureTrack({ videoId: "CCCCCCCCCCC", title: "Gone", importable: false }, { query: "gone" }), /isn’t available/);
  const failing = harness({ [trackA]: ["failed"] });
  await assert.rejects(failing.store.ensurePlayable(songA, { query: "first" }));
});

/** The same server, where asking about a song goes wrong `times` times. */
function broken(status: number, times: number, { post = false, items = true } = {}) {
  const { fetcher, calls } = backend({ [trackA]: ["downloading", "ready"] });
  const played: string[][] = [], failures: string[] = [], reports: string[] = [];
  let left = times, looks = 0;
  const store = new ImportStore({ sleep: async () => {}, pollMs: 1, play: (list) => played.push(list.map((entry) => entry.id)), append: () => {},
    onFailure: (_title, message) => failures.push(message), report: (message) => reports.push(message),
    fetcher: async (input, init) => {
      const url = String(input), hit = post ? url === "/api/music/acquisition/cobalt" : /cobalt\/[0-9a-f-]{36}$/.test(url);
      if (url === "/api/player/items" && times === Infinity) return Response.json({ items: items && ++looks > 3 ? [item(trackA)] : [] });
      if (hit && left-- > 0) return Response.json({ error: "Broken." }, { status });
      return fetcher(input, init);
    } });
  return { store, played, failures, reports, calls };
}

test("a song plays even when Mint refuses to say how far it is", async () => {
  const { store, played, failures } = broken(400, Infinity);
  store.play([songA], 0, { query: "first" });
  assert.deepEqual(store.getSnapshot().waiting, { videoId: songA.videoId, title: songA.title, artist: undefined, thumb: undefined });
  await idle(store);
  assert.deepEqual(played, [[trackA]]);
  assert.deepEqual(failures, []);
  assert.equal(store.getSnapshot().waiting, null);
});

test("a busy server is asked again without a word", async () => {
  for (const post of [true, false]) {
    const { store, played, failures } = broken(503, 3, { post });
    store.play([songA], 0, { query: "first" });
    for (let index = 0; index < 5; index++) await idle(store);
    assert.deepEqual([played, failures], [[[trackA]], []]);
  }
});

test("a fault in Mint is reported and leaves the song pressable", async () => {
  const { store, failures, reports } = broken(400, Infinity, { items: false });
  store.play([songA], 0, { query: "first" });
  for (let index = 0; index < 40 && !failures.length; index++) await idle(store);
  assert.equal(failures.length, 1);
  assert.match(reports[0]!, /answered 400/);
  assert.equal(store.status(songA), "failed");
});

test("a song that can't be had is dimmed, and only the pressed one is mentioned", async () => {
  const { store, failures } = harness({ [trackA]: ["ready"], [trackB]: ["failed"] }, { AAAAAAAAAAA: trackA, BBBBBBBBBBB: trackB });
  store.play([songA, songB], 0, { query: "first" }, true);
  await idle(store);
  assert.equal(store.status(songB), "unavailable");
  assert.deepEqual(failures, []);
  // An older listing doesn't bring it back, a newer one does.
  const listed = (stage: string) => store.seed([{ ...songB, library: { trackId: trackB, stage, progress: 0 } as never }]);
  listed("queued");
  assert.equal(store.status(songB), "unavailable");
  listed("ready");
  assert.notEqual(store.status(songB), "unavailable");
});
