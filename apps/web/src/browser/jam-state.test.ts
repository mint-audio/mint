import assert from "node:assert/strict";
import test from "node:test";
import {
  DRIFT_THRESHOLD_MS, canEdit, diffMembers, displayCode, driftDecision, expectedPositionMs, finishedNaturally, freshReactions, inviteLink, isStale, jamMove, jamPick, jamViewSchema, nextHost,
  localQueueIndex, normalizeCode, peopleLine, planQueueSync, seedJam, seekLock, type JamEntry, type JamMember, type JamView,
} from "./jam-state";
import { JamError, addToVisitedJam, pollJam, previewJam, searchVisitedJam, visitJam } from "./jam-api";
import { createServerClock } from "@/lib/playback-sync";
import { browserRoute } from "./routes";

const entry = (id: string): JamEntry => ({ entryId: id, trackId: `t-${id}`, title: id, artist: "a", addedBy: { userId: "u", name: "U" } });
const member = (userId: string, role: "host" | "guest" = "guest"): JamMember => ({ userId, name: userId, role });

test("expected position advances with the server clock only while playing", () => {
  const playing = { entryId: "a", playing: true, positionMs: 10_000, updatedAtMs: 1_000 };
  assert.equal(expectedPositionMs(playing, 4_500), 13_500);
  assert.equal(expectedPositionMs({ ...playing, playing: false }, 4_500), 10_000);
  assert.equal(expectedPositionMs(playing, 999_999, 20_000), 20_000);
  assert.equal(expectedPositionMs(playing, 500), 10_000);
});

test("estimated server clock uses the largest observed offset", () => {
  const clock = createServerClock(30_000);
  clock.observe(10_300, 10_000);
  clock.observe(10_120, 10_100);
  assert.equal(clock.now(10_200), 10_500);
});

test("drift is ignored below the threshold and corrected above it", () => {
  const base = { jamPlaying: true, localPlaying: true, lock: null, now: 0 };
  assert.equal(driftDecision({ ...base, expectedMs: 5_000, localMs: 5_000 + DRIFT_THRESHOLD_MS }), "none");
  assert.equal(driftDecision({ ...base, expectedMs: 5_000, localMs: 5_000 + DRIFT_THRESHOLD_MS + 1 }), "seek");
  assert.equal(driftDecision({ ...base, expectedMs: 9_000, localMs: 5_000 }), "seek");
});

test("a seek in flight locks out further corrections until it expires", () => {
  const lock = seekLock(1_000, 9_000);
  const input = { jamPlaying: true, localPlaying: true, expectedMs: 9_000, localMs: 2_000, lock };
  assert.equal(driftDecision({ ...input, now: 1_500 }), "none");
  assert.equal(driftDecision({ ...input, now: 1_000 + 2_500 }), "seek");
});

test("play state wins over position, and crossfades are left alone", () => {
  const base = { expectedMs: 1_000, localMs: 50_000, lock: null, now: 0 };
  assert.equal(driftDecision({ ...base, jamPlaying: true, localPlaying: false }), "play");
  assert.equal(driftDecision({ ...base, jamPlaying: false, localPlaying: true }), "pause");
  assert.equal(driftDecision({ ...base, jamPlaying: true, localPlaying: true, transitioning: true }), "none");
});

test("stale revisions never rewind a Jam", () => {
  const current = { id: "j", revision: 5 };
  assert.equal(isStale(current, { id: "j", revision: 4 }), true);
  assert.equal(isStale(current, { id: "j", revision: 5 }), true);
  assert.equal(isStale(current, { id: "j", revision: 6 }), false);
  assert.equal(isStale(current, { id: "other", revision: 1 }), false);
  assert.equal(isStale(null, { id: "j", revision: 0 }), false);
});

test("member diffs report others joining and leaving, never the listener", () => {
  const events = diffMembers([member("h", "host"), member("me"), member("x")], [member("h", "host"), member("me"), member("y")], "me");
  assert.deepEqual(events.map((event) => [event.kind, event.member.userId]), [["joined", "y"], ["left", "x"]]);
  assert.deepEqual(diffMembers([member("h")], [member("h"), member("me")], "me"), []);
});

test("guests change only songs they added, and only while the host lets them add", () => {
  const by = (id: string, userId: string): JamEntry => ({ ...entry(id), addedBy: { userId, name: userId } });
  const jam = (isHost: boolean, guestsCanAdd = true, guestsCanControl = false) => ({
    isHost, settings: { guestsCanAdd, guestsCanControl }, queue: [by("a", "h"), by("b", "me"), by("c", "h"), by("d", "me")],
  }) as JamView;
  assert.equal(canEdit(jam(false), by("b", "me"), "me"), true);
  assert.equal(canEdit(jam(false, true, true), by("a", "h"), "me"), false);
  assert.equal(canEdit(jam(false, false, true), by("b", "me"), "me"), false);
  assert.equal(canEdit(jam(true, false), by("a", "h"), "me"), true);
  // Own song up, own song down (asked for as the next song moving up), and someone else's song.
  assert.deepEqual(jamMove(jam(false), "me", "b", "a"), { entryId: "b", toIndex: 0 });
  assert.deepEqual(jamMove(jam(false), "me", "c", "b"), { entryId: "b", toIndex: 2 });
  assert.equal(jamMove(jam(false), "me", "a", "c"), null);
  assert.deepEqual(jamMove(jam(true), "me", "a", "d"), { entryId: "a", toIndex: 2 });
  assert.equal(jamMove(jam(true), "me", "a", "gone"), null);
  // Dropped below a song, from above and from below it.
  assert.equal(jamMove(jam(true), "me", "a", "c", true)?.toIndex, 2);
  assert.equal(jamMove(jam(true), "me", "c", "a", true)?.toIndex, 1);
});

test("playing a list brings in all of it, or from the tapped song on; a guest's tap adds that song", () => {
  const list = ["a", "b", "c"];
  assert.deepEqual(jamPick(list, undefined, true), list);
  assert.deepEqual(jamPick(list, undefined, false), list);
  assert.deepEqual(jamPick(list, 1, true), ["b", "c"]);
  assert.deepEqual(jamPick(list, 1, false), ["b"]);
  assert.equal(jamPick(Array(900).fill("x"), 10, true).length, 500);
});

test("queue plans append only when the loaded queue is an unchanged prefix", () => {
  const queue = [entry("a"), entry("b"), entry("c")];
  assert.deepEqual(planQueueSync(["a", "b", "c"], queue), { kind: "same" });
  assert.deepEqual(planQueueSync(["a", "b"], queue), { kind: "append", entries: [queue[2]] });
  assert.deepEqual(planQueueSync(["a", "c", "b"], queue), { kind: "reload" });
  assert.deepEqual(planQueueSync(["a", "b", "c", "d"], queue), { kind: "reload" });
  assert.deepEqual(planQueueSync([], queue), { kind: "reload" });
});

test("local queue index accounts for the engine's queue window", () => {
  const state = { queue: [{ queueId: "7" }, { queueId: "8" }, { queueId: "9" }], queueOffset: 100, track: { queueId: "8" } };
  assert.equal(localQueueIndex(state), 101);
  assert.equal(localQueueIndex({ ...state, track: null }), -1);
});

test("natural finishes are told apart from skips", () => {
  assert.equal(finishedNaturally({ time: 178_000, duration: 180_000 }), true);
  assert.equal(finishedNaturally({ time: 40_000, duration: 180_000 }), false);
  assert.equal(finishedNaturally({ time: 0, duration: 0 }), false);
});

test("codes are normalised and invite links use the code only", () => {
  assert.equal(normalizeCode(" ab-c 12 "), "ABC12");
  assert.equal(displayCode("abcdef"), "ABC DEF");
  assert.equal(inviteLink("https://mint.test", "ab cd"), "https://mint.test/app/jam/ABCD");
});

test("an invite names the first few people", () => {
  const people = (...names: string[]) => names.map((name) => ({ name }));
  assert.equal(peopleLine(people("Ada")), "Ada");
  assert.equal(peopleLine(people("Ada", "Bo")), "Ada and Bo");
  assert.equal(peopleLine(people("Ada", "Bo", "Cy", "Di", "Ed")), "Ada, Bo, Cy and 2 more");
});

test("an ended invite is told apart from one that couldn't be checked", async () => {
  const view = { id: "j", name: "Road trip", hostId: "h", guestsCanAdd: true, members: [{ userId: "h", name: "Ada" }] };
  assert.deepEqual(await previewJam("ABCD", undefined, async (url) => { assert.equal(url, "/api/jams/preview/ABCD"); return Response.json(view); }), view);
  for (const status of [404, 503]) {
    await assert.rejects(previewJam("ABCD", undefined, async () => Response.json({ error: "no" }, { status })),
      (error) => error instanceof JamError && error.status === status);
  }
});

test("join links route to the invite page", () => {
  assert.deepEqual(browserRoute("/app/jam/abc-123", new URLSearchParams()), { kind: "jam", code: "ABC123" });
  assert.deepEqual(browserRoute("/app/jam/x", new URLSearchParams()), { kind: "not-found" });
});

test("numeric server entry ids are kept as strings", () => {
  const view = jamViewSchema.parse({
    id: "j", code: "ABCD", name: "n", hostId: "h", isHost: true, role: "host", settings: { guestsCanAdd: true, guestsCanControl: false },
    members: [], queue: [{ entryId: 7, trackId: "t", title: "a", artist: "b", addedBy: { userId: "h", name: "H" } }],
    playback: { entryId: 7, playing: false, positionMs: 0, updatedAtMs: 1 }, serverNowMs: 1, revision: 1,
  });
  assert.equal(view.queue[0]!.entryId, "7");
  assert.equal(view.playback.entryId, "7");
});

test("a new seek elsewhere overrides a settling one immediately", () => {
  const lock = seekLock(1_000, 9_000);
  const input = { expectedMs: 9_300, localMs: 5_000, jamPlaying: true, localPlaying: true, lock, now: 1_300 };
  assert.equal(driftDecision(input), "none");
  assert.equal(driftDecision({ ...input, expectedMs: 40_000 }), "seek");
});

test("a new Jam goes on with the songs, position and pause its host had", async () => {
  const steps = async (ids: string[], at: { positionMs: number; playing: boolean } | null, starts = ids[0]!) => {
    const sent: object[] = [];
    await seedJam(ids, at, async (step) => { sent.push(step.body); return { queue: [{ entryId: 1, trackId: starts }], playback: { entryId: 1 } }; });
    return sent;
  };
  const queue = { op: "replace", trackIds: ["a", "b"], startIndex: 0 };
  assert.deepEqual(await steps(["a", "b", "a"], { positionMs: 42_000.4, playing: true }), [queue, { action: "seek", positionMs: 42_000 }]);
  assert.deepEqual(await steps(["a", "b"], { positionMs: 300, playing: false }), [queue, { action: "pause", positionMs: 300 }]);
  assert.deepEqual(await steps(["a", "b"], null), [queue]);
  assert.deepEqual(await steps([], { positionMs: 5_000, playing: true }), []);
  // The playing song was a private upload, so the Jam begins with the next one, from its start.
  assert.deepEqual(await steps(["a", "b"], { positionMs: 42_000, playing: true }, "b"), [queue]);
});

test("only a host with someone to take over can leave without ending the Jam", () => {
  const jam = { isHost: true, nextHostId: "b", members: [{ userId: "a" }, { userId: "b" }] };
  assert.equal(nextHost(jam)?.userId, "b");
  assert.equal(nextHost({ ...jam, isHost: false }), undefined);
  assert.equal(nextHost({ ...jam, nextHostId: null }), undefined);
  assert.equal(nextHost({ ...jam, nextHostId: undefined }), undefined);
});

test("a visitor sees the Jam, adds by name, and is told why a song didn't go in", async () => {
  const song = { entryId: 7, current: true, title: "Song", artist: "Band", artworkUrl: null, addedBy: "Sam" };
  const visit = { open: true, name: "Party", hostName: "Ada", playing: true, queue: [song] };
  assert.deepEqual(await visitJam("ABCD", undefined, async (url) => { assert.equal(url, "/api/jams/visit/ABCD"); return Response.json(visit); }), { ...visit, queue: [{ ...song, entryId: "7" }] });
  assert.deepEqual(await visitJam("ABCD", undefined, async () => Response.json({ open: false })), { open: false });
  await addToVisitedJam("ABCD", "Sam", "t", async (url, init) => {
    assert.equal(url, "/api/jams/visit/ABCD/add");
    assert.equal(init?.body, JSON.stringify({ name: "Sam", trackId: "t" }));
    return Response.json({ ok: true });
  });
  await assert.rejects(addToVisitedJam("ABCD", "Sam", "t", async () => Response.json({ error: "The Jam queue is full." }, { status: 409 })), { message: "The Jam queue is full." });
  // The search route speaks in codes, which aren't for people.
  await assert.rejects(searchVisitedJam("ABCD", "x", undefined, async () => Response.json({ error: "rate_limited" }, { status: 429 })), { message: "That’s a lot of searching. Wait a moment." });
});

test("a reaction is shown once, and not again on the device that sent it", async () => {
  const reacted = [{ id: 5, emoji: "🔥", from: "me" }, { id: 6, emoji: "👏", from: "tv" }, { id: 4, emoji: "😂", from: "tv" }];
  assert.deepEqual(freshReactions(reacted, 4, "me"), { seen: 6, emoji: ["👏"] });
  assert.deepEqual(freshReactions(undefined, 6, "me"), { seen: 6, emoji: [] });
  const asked: string[] = [];
  const answer = (async (url: string) => { asked.push(url); return Response.json({ unchanged: true, revision: 3, serverNowMs: 9, reacted }); }) as typeof fetch;
  assert.deepEqual((await pollJam("j", 3, new AbortController().signal, 4, answer)).reacted, reacted);
  // An older server refuses the question, so it isn't asked.
  await pollJam("j", 3, new AbortController().signal, undefined, answer);
  assert.deepEqual(asked, ["/api/jams/j?since=3&wait=1&seen=4", "/api/jams/j?since=3&wait=1"]);
});
