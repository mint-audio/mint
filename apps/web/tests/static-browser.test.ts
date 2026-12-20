import assert from "node:assert/strict";
import test from "node:test";
import { browserLogin, browserLogout, browserRequestAccess, browserSession } from "../src/browser/auth-api";
import { safeMemberDestination } from "../src/browser/navigation";
import { sharedLink } from "../src/browser/open-in-app";
import { browserRoute, browserSettingsSection } from "../src/browser/routes";
import { submitIssueReport } from "../src/lib/issue-report-client";
import { musicRequest, onlyLike } from "../src/lib/music-client";
import { spotifyImportClient } from "../src/lib/spotify-import-client";
import { loadImportAvailability, ImportAvailabilityView } from "../src/browser/settings";
import * as React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { followSong, importable, requestSong, searchCatalog } from "../src/browser/catalog-api";

const user = {
  id: "00000000-0000-4000-8000-000000000001",
  name: "Mint Listener",
  email: "listener@example.test",
  role: "user",
  status: "active",
};

function transport(responses: Response[]) {
  const calls: { url: string; init?: RequestInit }[] = [];
  const fetcher: typeof fetch = async (input, init) => {
    calls.push({ url: String(input), init });
    const response = responses.shift();
    assert.ok(response, "unexpected fetch");
    return response;
  };
  return { calls, fetcher };
}

const json = (body: unknown, status = 200) => Response.json(body, { status });
const html = () => new Response("<!doctype html><title>shell</title>", {
  headers: { "content-type": "text/html" },
});

const cobaltSource = { id: "Abcdefghi_1", music_video_type: "MUSIC_VIDEO_TYPE_ATV", duration_seconds: 180,
  artist_ids: ["UCabcdefghijklmnopqrstuv"] };

test("Spotify import return opens music imports without overriding an explicit settings section", () => {
  assert.equal(browserSettingsSection(new URLSearchParams("section=services&spotify_import=abc")), "services");
  assert.equal(browserSettingsSection(new URLSearchParams("spotify_import_error=1")), "services");
  assert.equal(browserSettingsSection(new URLSearchParams("section=history&spotify_import=abc")), "history");
  assert.equal(browserSettingsSection(new URLSearchParams()), null);
});

test("Import availability is verified before offering connection", async () => {
  const none = { services: [], lists: false };
  const spotify = { id: "spotify", name: "Spotify", links: true, example: "https://open.spotify.com/playlist/…", account: true };
  const videos = { id: "videos", name: "Videos", links: true, example: null, account: false };
  const mock = transport([json({ configured: false, services: [], offer: false, imports: [] }),
    json({ configured: true, services: [spotify, videos], lists: true, offer: false, imports: [] }),
    json({ offer: false, imports: [] }), json({ error: "Settings unavailable." }, 503)]);
  assert.deepEqual(await loadImportAvailability(undefined, mock.fetcher), none);
  assert.deepEqual(await loadImportAvailability(undefined, mock.fetcher), { services: [spotify, videos], lists: true });
  await assert.rejects(loadImportAvailability(undefined, mock.fetcher), /could not be verified/);
  await assert.rejects(loadImportAvailability(undefined, mock.fetcher), /Settings unavailable/);
  assert.equal(mock.calls[0]?.url, "/api/spotify-import");
  assert.equal(mock.calls[0]?.init?.credentials, "same-origin");
  assert.equal(mock.calls[0]?.init?.cache, "no-store");
  await assert.rejects(loadImportAvailability(undefined, async () => { throw new Error("offline"); }), /Check your connection/);
  const render = (availability: Parameters<typeof ImportAvailabilityView>[0]["availability"]) =>
    renderToStaticMarkup(React.createElement(ImportAvailabilityView, { availability, importId: null, error: null }));
  const previous = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try {
    assert.match(render({ status: "loading" }), /Checking import availability/);
    assert.match(render({ status: "error", message: "Try again." }), /role="alert"/);
    const unconfigured = render({ status: "ready", choices: none });
    assert.match(unconfigured, /Signing in to another service isn’t set up here yet\. Ask your administrator\./);
    assert.doesNotMatch(unconfigured, /Sign in with|Spotify|Videos/);
    const account = render({ status: "ready", choices: { services: [{ ...spotify, links: false }], lists: false } });
    assert.match(account, /Sign in with Spotify to import/);
    assert.doesNotMatch(account, /Videos/);
    // Without a plugin for it, no link is asked for.
    const listed = render({ status: "ready", choices: { services: [], lists: true } });
    assert.match(listed, /Your songs/);
    assert.match(listed, /Choose files/);
    assert.doesNotMatch(listed, /administrator|Sign in|Or bring your whole library|link to/);
    const linked = render({ status: "ready", choices: { services: [videos], lists: true } });
    assert.match(linked, /Playlist link or songs/);
    assert.match(linked, /link to a public Videos playlist/);
    assert.doesNotMatch(linked, /Sign in|Or bring your whole library/);
    const both = render({ status: "ready", choices: { services: [spotify, videos], lists: true } });
    assert.match(both, /public Spotify or Videos playlist/);
    assert.match(both, /Or bring your whole library/);
  } finally {
    if (previous) Object.defineProperty(globalThis, "React", previous);
    else Reflect.deleteProperty(globalThis, "React");
  }
});

test("Spotify import browser uses cookie API for selection and surfaces server errors", async () => {
  const detail = { id: user.id, status: "ready", error: null, createdAt: "2026-01-01T00:00:00Z",
    counts: { pending: 0, imported: 0, failed: 0 }, sources: [], failed: [] };
  const mock = transport([json({ offer: false, imports: [] }), json(detail),
    json({ error: "Spotify is not configured." }, 503)]);
  const original = globalThis.fetch;
  globalThis.fetch = mock.fetcher;
  try {
    assert.deepEqual((await spotifyImportClient.overview()).imports, []);
    assert.equal((await spotifyImportClient.select(user.id, [user.id], true)).status, "ready");
    await assert.rejects(spotifyImportClient.start("spotify"), /Spotify is not configured/);
    assert.deepEqual(mock.calls.map(({ url, init }) => [url, init?.method ?? "GET", init?.credentials]), [
      ["/api/spotify-import", "GET", "same-origin"],
      [`/api/spotify-import/${user.id}`, "PATCH", "same-origin"],
      ["/api/spotify-import/start", "POST", "same-origin"],
    ]);
    assert.deepEqual(JSON.parse(String(mock.calls[1]?.init?.body)), { sourceIds: [user.id], selected: true });
    assert.deepEqual(JSON.parse(String(mock.calls[2]?.init?.body)), { service: "spotify" });
  } finally {
    globalThis.fetch = original;
  }
});

test("catalog imports pin exactly the selected verified source using private cookie transport", async () => {
  const mock = transport([json({ trackId: user.id, stage: "downloading", needsQueue: true })]);
  await requestSong({ query: "Fictional Song artist" }, cobaltSource.id, undefined, mock.fetcher);
  assert.equal(mock.calls[0]?.url, "/api/music/acquisition/cobalt");
  assert.deepEqual(JSON.parse(String(mock.calls[0]?.init?.body)), { query: "Fictional Song artist", videoId: cobaltSource.id });
  assert.equal(mock.calls[0]?.init?.credentials, "same-origin");
  assert.equal(mock.calls[0]?.init?.cache, "no-store");
  assert.equal(mock.calls[0]?.init?.redirect, "error");
  for (const source of [{ ...cobaltSource, music_video_type: null }, { ...cobaltSource, id: "short" },
    { ...cobaltSource, duration_seconds: 0 }, { ...cobaltSource, duration_seconds: 3601 },
    { ...cobaltSource, artist_ids: [] }, { ...cobaltSource, artist_ids: ["UCshort"] },
    { ...cobaltSource, music_video_type: "MUSIC_VIDEO_TYPE_UGC" }]) {
    assert.equal(importable(source), false);
  }
  assert.equal(importable({ ...cobaltSource, artist_ids: [`MPLA${cobaltSource.artist_ids[0]}`] }), true);
  assert.equal(importable({ ...cobaltSource, music_video_type: "MUSIC_VIDEO_TYPE_OMV" }), true);
});

test("search preserves source evidence and missing evidence stays honestly unverified", async () => {
  const base = { key: "ytmusic:song:Abcdefghi_1", provider_id: cobaltSource.id, title: "Song", artist: "Artist", album: null };
  const mock = transport([json({ source: "ytmusic", results: [{ ...base, ...cobaltSource }, base], has_more: false })]);
  const result = await searchCatalog("Song", "ytmusic", "song", "us", undefined, mock.fetcher);
  const verified = result.results[0]!;
  const missing = result.results[1]!;
  assert.equal(importable({ ...verified, id: verified.provider_id }), true);
  assert.equal(importable({ ...missing, id: missing.provider_id }), false);
  assert.equal(missing.music_video_type, null);
});

test("catalog import progress becomes playable only after authoritative ready and member player-item lookup", async () => {
  const status = { trackId: user.id, stage: "downloading", progress: 0.3, error: null, detail: "Downloading audio" };
  const playerItem = { id: user.id, type: "track", title: "Real imported song" };
  const mock = transport([json(status), json({ ...status, stage: "ready", progress: 1 }), json({ items: [playerItem] })]);
  const stages: string[] = [];
  const item = await followSong(user.id, new AbortController().signal, (value) => stages.push(value.stage), mock.fetcher, 0, 3);
  assert.deepEqual(stages, ["downloading", "ready"]);
  assert.deepEqual(item, playerItem);
  assert.equal(mock.calls[2]?.url, "/api/player/items");
  assert.deepEqual(JSON.parse(String(mock.calls[2]?.init?.body)), { ids: [user.id] });
});

test("HTTP 200 failed imports expose server errors and never fetch playable items", async () => {
  const mock = transport([json({ trackId: user.id, stage: "failed", needsQueue: false }),
    json({ trackId: user.id, stage: "failed", progress: 0, error: "Demo returned no audio.", detail: null })]);
  const outcome = await requestSong({ query: "Song" }, cobaltSource.id, undefined, mock.fetcher);
  await assert.rejects(followSong(outcome.trackId, new AbortController().signal, () => {}, mock.fetcher, 0, 2), /returned no audio/);
  assert.equal(mock.calls.length, 2);
  await assert.rejects(requestSong({ query: "Song" }, cobaltSource.id, undefined, transport([json({ error: "Source changed." }, 409)]).fetcher), /Source changed/);
});

test("status checks are bounded, cancellable and reject mismatched or unavailable player data", async () => {
  const status = { trackId: user.id, stage: "downloading", progress: 0, error: null, detail: null };
  await assert.rejects(followSong(user.id, new AbortController().signal, () => {}, transport([json(status)]).fetcher, 0, 1), /still processing/);
  const controller = new AbortController();
  const mock = transport([json(status)]);
  await assert.rejects(followSong(user.id, controller.signal, () => controller.abort(), mock.fetcher, 0, 2));
  assert.equal(mock.calls.length, 1);
  await assert.rejects(requestSong({ query: "Song" }, cobaltSource.id, controller.signal, transport([]).fetcher), /abort/i);
  await assert.rejects(followSong(user.id, new AbortController().signal, () => {},
    transport([json({ ...status, trackId: "00000000-0000-4000-8000-000000000002" })]).fetcher, 0, 1), /could not be verified/);
  await assert.rejects(followSong(user.id, new AbortController().signal, () => {},
    transport([json({ ...status, stage: "ready" }), json({ items: [] })]).fetcher, 0, 1), /Playback is not available/);
});

test("post-login destinations remain same-origin member routes", () => {
  const origin = "https://mint.example.test";
  assert.equal(safeMemberDestination("/app/library?q=radio#here", origin), "/app/library?q=radio#here");
  assert.equal(safeMemberDestination("/app/../app/search?q=song", origin), "/app/search?q=song");
  assert.equal(safeMemberDestination("/oauth/authorize?client_id=a&state=b", origin), "/oauth/authorize?client_id=a&state=b");
  assert.equal(safeMemberDestination("/oauth/token", origin), "/app");
  for (const bad of [null, "", "//evil.test/app", "https://evil.test/app", "/\\evil.test/app",
    "/app\\@evil.test/", "/app/\nother", "/browse", "/application", "/app/../login"]) {
    assert.equal(safeMemberDestination(bad, origin), "/app");
  }
});

test("legacy URLs retain their destinations and unsupported routes are explicit", () => {
  assert.deepEqual(browserRoute("/app/library", new URLSearchParams("tab=albums&q=abc")), {
    kind: "redirect", href: "/app/library?q=abc&type=album",
  });

  assert.deepEqual(browserRoute("/app/music", new URLSearchParams("view=search&q=blue")), {
    kind: "redirect", href: "/app/search?q=blue",
  });
  assert.deepEqual(browserRoute("/app/collections/old%20id", new URLSearchParams("tab=history")), {
    kind: "redirect", href: "/app/collection/old%20id?tab=history",
  });
  assert.deepEqual(browserRoute("/app/library/albums/al_123", new URLSearchParams()), {
    kind: "library", collection: { kind: "album", id: "al_123" },
  });
  assert.deepEqual(browserRoute("/app/discover/mixes", new URLSearchParams("mode=rediscover")), { kind: "mix", id: "rediscover" });
  assert.deepEqual(browserRoute("/app/discover/mixes", new URLSearchParams("mode=for-you")), { kind: "mix", id: "daily" });
  assert.deepEqual(browserRoute("/app/library/albums/%ZZ", new URLSearchParams()), { kind: "not-found" });
  assert.deepEqual(browserRoute("/app/artist/UCabc_DEF-123", new URLSearchParams()), { kind: "artist", id: "UCabc_DEF-123" });
  assert.deepEqual(browserRoute("/app/album/MPREb_abc123", new URLSearchParams()), { kind: "album", id: "MPREb_abc123" });
  for (const bad of ["/app/artist/MPREb_abc", "/app/artist/UC%2F..", "/app/album/UCabc", "/app/album/", "/app/album/MPREb_a/extra"]) {
    assert.deepEqual(browserRoute(bad, new URLSearchParams()), { kind: "not-found" }, bad);
  }
  assert.deepEqual(browserRoute("/app/collection/123", new URLSearchParams()), { kind: "collection", id: "123" });
  assert.deepEqual(browserRoute("/app/collection/%ZZ", new URLSearchParams()), { kind: "not-found" });
  assert.deepEqual(browserRoute("/app/collection", new URLSearchParams()), { kind: "collections", tab: "playlists" });
  assert.deepEqual(browserRoute("/app/collection", new URLSearchParams("tab=likes")), { kind: "collections", tab: "likes" });
  for (const [path, query] of [["/app/collection", "tab=history"], ["/app/collection", "tab=HISTORY&source=mint"], ["/app/history", ""]] as const) {
    assert.deepEqual(browserRoute(path, new URLSearchParams(query)), { kind: "redirect", href: "/app/settings?section=history" }, `${path}?${query}`);
  }
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams()), { kind: "admin-accounts" });
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=requests")), { kind: "admin-accounts" });
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=analysis")), { kind: "admin-analysis" });
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=spotify")), { kind: "admin-plugins" });
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=youtube")), { kind: "admin-plugins" });
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=wrapped")), { kind: "admin-wrapped" });
  assert.deepEqual(browserRoute("/app/wrapped", new URLSearchParams()), { kind: "wrapped" });
  for (const query of ["tab=downloads", "kind=album", "tab=playlists&source=spotify"]) {
    assert.deepEqual(browserRoute("/app/collection", new URLSearchParams(query)), { kind: "unavailable", title: "Your Library" });
  }
  for (const query of ["tab=albums", "tab=Collaborative", "tab=folders&folder=favs"]) {
    assert.deepEqual(browserRoute("/app/collection", new URLSearchParams(query)), { kind: "collections", tab: "playlists" }, query);
  }
});

test("music requests preserve cookie transport and surface conflicts and invalid responses", async () => {
  const original = globalThis.fetch;
  const mock = transport([json({ id: user.id }, 201), json({ error: "Reload the playlist." }, 409), html()]);
  globalThis.fetch = mock.fetcher;
  try {
    assert.deepEqual(await musicRequest("collections", "POST", { title: "Test" }), { id: user.id });
    assert.equal(mock.calls[0]?.init?.credentials, "same-origin");
    assert.equal(mock.calls[0]?.init?.cache, "no-store");
    assert.equal(mock.calls[0]?.init?.redirect, "error");
    assert.deepEqual(JSON.parse(String(mock.calls[0]?.init?.body)), { title: "Test" });
    await assert.rejects(musicRequest("collections/id", "PATCH", { revision: 1 }), /Reload the playlist/);
    await assert.rejects(musicRequest("likes"), /invalid response/);
  } finally {
    globalThis.fetch = original;
  }
});

test("parts of a page share one read, but never one from before a change", async () => {
  const original = globalThis.fetch, answers: ((value: Response) => void)[] = [];
  globalThis.fetch = (() => new Promise<Response>((resolve) => answers.push(resolve))) as typeof fetch;
  try {
    const first = musicRequest("collections"), second = musicRequest("collections");
    assert.equal(answers.length, 1);
    const change = musicRequest("collections", "POST", {}), after = musicRequest("collections");
    assert.equal(answers.length, 3);
    answers[0]!(json({ now: "before" }));
    assert.deepEqual([await first, await second], [{ now: "before" }, { now: "before" }]);
    assert.equal(musicRequest("collections"), after, "an older answer leaves the newer read in place");
    answers[1]!(json({})); answers[2]!(json({ now: "after" }));
    await change;
    assert.deepEqual(await after, { now: "after" });
    const next = musicRequest("collections");
    assert.equal(answers.length, 4);
    answers[3]!(json({}, 500));
    await assert.rejects(next);
  } finally { globalThis.fetch = original; }
});

test("a change says what it was, so a list can tell a like from the rest", async () => {
  const original = globalThis.fetch, seen: boolean[] = [], page = new EventTarget();
  page.addEventListener("mint:music-changed", (event) => seen.push(onlyLike(event)));
  Object.defineProperty(globalThis, "window", { value: page, configurable: true });
  globalThis.fetch = (async () => json({ ok: true })) as typeof fetch;
  try {
    await musicRequest(`likes/${user.id}`, "PUT");
    await musicRequest(`collections/${user.id}`, "PATCH", {});
    page.dispatchEvent(new Event("mint:music-changed"));
    assert.deepEqual(seen, [true, false, false]);
  } finally { globalThis.fetch = original; Reflect.deleteProperty(globalThis, "window"); }
});

test("login uses same-origin JSON and verifies the cookie session before succeeding", async () => {
  const { calls, fetcher } = transport([json({ user }), json({ user })]);
  assert.deepEqual(await browserLogin(user.email, "secret", fetcher), user);
  assert.deepEqual(calls.map(({ url }) => url), ["/api/browser-auth/login", "/api/browser-auth/session"]);
  for (const { init } of calls) {
    assert.equal(init?.credentials, "same-origin");
    assert.equal(init?.mode, "cors");
    assert.equal(init?.cache, "no-store");
    assert.equal(init?.redirect, "error");
  }
  assert.equal(calls[0]?.init?.method, "POST");
  assert.deepEqual(JSON.parse(String(calls[0]?.init?.body)), { email: user.email, password: "secret" });
  assert.equal(calls[1]?.init?.method, "GET");
  assert.equal(calls[1]?.init?.body, undefined);
});

test("failed, malformed, missing-cookie and mismatched-cookie logins never succeed", async () => {
  const denied = transport([json({ error: "Wrong email or password." }, 401)]);
  await assert.rejects(browserLogin(user.email, "bad", denied.fetcher), /Wrong email or password/);
  assert.equal(denied.calls.length, 1);
  await assert.rejects(browserLogin(user.email, "secret", transport([html()]).fetcher), /could not be confirmed/);
  await assert.rejects(browserLogin(user.email, "secret", transport([json({ user }), json({}, 401)]).fetcher), /cookies are enabled/);
  await assert.rejects(browserLogin(user.email, "secret", transport([
    json({ user }), json({ user: { ...user, id: "00000000-0000-4000-8000-000000000002" } }),
  ]).fetcher), /could not be confirmed/);
});

test("session and sign-out reject unverified success", async () => {
  assert.equal(await browserSession(transport([json({}, 401)]).fetcher), null);
  await assert.rejects(browserSession(transport([html()]).fetcher), /session could not be verified/);
  await assert.rejects(browserSession(transport([json({ user: { ...user, status: "disabled" } })]).fetcher), /session could not be verified/);
  await browserLogout(transport([json({ ok: true })]).fetcher);
  await assert.rejects(browserLogout(transport([html()]).fetcher), /Sign-out could not be confirmed/);
  await assert.rejects(browserLogout(transport([json({ error: "Origin not allowed." }, 403)]).fetcher), /Origin not allowed/);
});

test("request-access preserves field errors without echoing passwords or trusting malformed success", async () => {
  const input = { name: user.name, email: user.email, password: "secret", confirm: "secret", note: "hello", website: "" };
  const rejected = transport([json({ fieldErrors: { password: "Use a longer password." },
    values: { name: user.name, email: user.email, note: "hello", password: "secret" } }, 400)]);
  assert.deepEqual(await browserRequestAccess(input, rejected.fetcher), { fieldErrors: { password: "Use a longer password." } });
  assert.deepEqual(JSON.parse(String(rejected.calls[0]?.init?.body)), input);
  assert.deepEqual(await browserRequestAccess(input, transport([json({ ok: true })]).fetcher), { ok: true });
  assert.deepEqual(await browserRequestAccess(input, transport([html()]).fetcher), { error: "Account requests are unavailable. Try again later." });
  assert.deepEqual(await browserRequestAccess(input, transport([json({ error: "Try again in an hour." }, 429)]).fetcher), { error: "Try again in an hour." });
});

test("issue reporting requires a confirmed persisted report and exposes unavailable routes", async () => {
  const input = { category: "playback" as const, message: "A song will not play", context: null };
  const saved = transport([json({ id: user.id, createdAt: "2025-01-02T03:04:05.000Z" }, 201)]);
  await submitIssueReport(input, saved.fetcher);
  assert.equal(saved.calls[0]?.url, "/api/issue-reports");
  assert.equal(saved.calls[0]?.init?.credentials, "same-origin");
  assert.equal(saved.calls[0]?.init?.mode, "cors");
  assert.deepEqual(JSON.parse(String(saved.calls[0]?.init?.body)), input);
  await assert.rejects(submitIssueReport(input, transport([html()]).fetcher), /could not be confirmed/);
  await assert.rejects(submitIssueReport(input, transport([json({ error: "not found" }, 404)]).fetcher), /not available/);
  await assert.rejects(submitIssueReport(input, transport([json({ error: "Try again later." }, 503)]).fetcher), /Try again later/);
});

test("a shared link opens its song, and an app link also waits behind sign-in", () => {
  const song = "10000000-0000-4000-8000-000000000001";
  assert.deepEqual(browserRoute(`/app/song/${song}`, new URLSearchParams()), { kind: "song", id: song });
  assert.equal(browserRoute("/app/song/nope", new URLSearchParams()).kind, "not-found");
  assert.equal(sharedLink("https://music.example.com/app/jam/ABCDEF"), "mint://music.example.com/app/jam/ABCDEF");
  assert.equal(sharedLink(`https://music.example.com/login?next=${encodeURIComponent(`/app/album/MPREb_x?song=${song}`)}`),
    `mint://music.example.com/app/album/MPREb_x?song=${song}`);
  assert.equal(sharedLink("https://music.example.com/login?next=https://evil.example/app/jam/ABC"), null);
  assert.equal(sharedLink("https://music.example.com/app"), null);
});
