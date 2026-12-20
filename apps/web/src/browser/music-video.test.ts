import assert from "node:assert/strict";
import test from "node:test";
import { followVideo, noVideo, videoStart, type MusicVideo } from "./music-video";

function server(...answers: (string | number)[]) {
  const calls: string[] = [];
  const request = (async (path: string, init?: RequestInit) => {
    calls.push(`${init?.method} ${path}`);
    const next = answers.length > 1 ? answers.shift()! : answers[0]!;
    return typeof next === "number" ? new Response("{}", { status: next }) : Response.json({ state: next });
  }) as typeof fetch;
  return { calls, request };
}
const follow = (request: typeof fetch) => {
  const seen: MusicVideo[] = [];
  const video = followVideo(request, "song", next => seen.push(next), 1);
  return { seen, ...video, last: () => seen.at(-1) ?? noVideo };
};
const settle = () => new Promise(done => setTimeout(done, 20));

test("the switch is only offered for songs with a video", async () => {
  for (const [answer, offered] of [["none", false], ["available", true], ["ready", true], [503, false]] as const) {
    const video = follow(server(answer).request);
    await settle();
    assert.equal(video.last().offered, offered, String(answer));
    assert.equal(video.last().showing, false, "a song always starts as a song");
  }
});

test("a dropped connection doesn't hide the switch", async () => {
  const video = follow(server(502, "available").request);
  await settle();
  assert.equal(video.last().offered, true);
});

test("the song keeps playing until the video is ready", async () => {
  const { request, calls } = server("available", "preparing", "preparing", "ready");
  const video = follow(request);
  await settle();
  await video.choose(true);
  assert.deepEqual(calls.map(call => call.split(" ")[0]), ["GET", "POST", "GET", "GET"]);
  assert.ok(video.seen.some(state => state.preparing && !state.showing));
  assert.deepEqual(video.last(), { offered: true, preparing: false, showing: true, failed: false });
  await video.choose(false);
  assert.equal(video.last().showing, false);
});

test("changing back, or the song, stops the wait", async () => {
  const video = follow(server("available", "preparing").request);
  await settle();
  void video.choose(true);
  await settle();
  await video.choose(false);
  await settle();
  assert.deepEqual(video.last(), { offered: true, preparing: false, showing: false, failed: false });
  void video.choose(true);
  video.close();
  const { length } = video.seen;
  await settle();
  assert.equal(video.seen.length, length);
});

test("a video the plugin refuses leaves the song alone", async () => {
  const gone = follow(server("available", "preparing", "none").request);
  await settle();
  await gone.choose(true);
  assert.deepEqual(gone.last(), { offered: false, preparing: false, showing: false, failed: true });
  const later = follow(server("available", "preparing", "available").request);
  await settle();
  await later.choose(true);
  assert.deepEqual(later.last(), { offered: true, preparing: false, showing: false, failed: true });
});

test("a video with an intro starts at its beginning", () => {
  assert.equal(videoStart(60, 200, 201), 60);
  assert.equal(videoStart(60, 200, 263), 0);
  assert.equal(videoStart(200, 200, 200), 0);
  assert.equal(videoStart(60, 0, 1), 0);
});
