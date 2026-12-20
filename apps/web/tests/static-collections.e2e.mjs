import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const modulePath = process.env.MINT_E2E_PLAYWRIGHT;
if (!modulePath) throw new Error("Set MINT_E2E_PLAYWRIGHT to the Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(modulePath)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const dist = process.env.MINT_E2E_DIST ? resolve(process.env.MINT_E2E_DIST) : join(web, "dist");
const user = { id: "00000000-0000-4000-8000-000000000001", name: "Listener", email: "listener@example.test", role: "user", status: "active" };
const id = "00000000-0000-4000-8000-000000000002";
const secondId = "00000000-0000-4000-8000-000000000008";
const trackId = "00000000-0000-4000-8000-000000000003";
const entryIds = ["00000000-0000-4000-8000-000000000004", "00000000-0000-4000-8000-000000000005"];
const track = { id: trackId, title: "Test song", artist: "Test artist", album: "Test album", year: null,
  durationSec: 10, stage: "ready", progress: 1, detail: null, source: null, artworkUrl: "", youtubeVideoId: null, updatedAt: "2025-01-01T00:00:00Z" };
const item = { id: trackId, type: "track", title: track.title, artist: track.artist, duration: 10000 };
const calls = [];
let member = false, liked = false, revision = 1, title = "First playlist", entries = [], exists = false;
let rules = null;
let failDetail = false, failTicket = false;
let includeSecond = false, detailGate = null;
const record = () => ({ id, ownerId: user.id, title, description: "", artworkUrl: null, rules, revision,
  role: "owner", pinned: false, folderId: null, createdAt: "2025-01-01T00:00:00Z", updatedAt: "2025-01-01T00:00:00Z" });
const secondRecord = () => ({ ...record(), id: secondId, title: "Second playlist" });

const browser = await chromium.launch({ headless: true });
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.addInitScript(() => {
    window.sockets = [];
    class Socket {
      static CLOSED = 3;
      readyState = 1;
      constructor(url) { this.url = String(url); window.sockets.push(this); queueMicrotask(() => this.onopen?.()); }
      send() { this.onmessage?.({ data: '{"type":"pong"}' }); }
      close() { this.readyState = 3; this.onclose?.({ code: 1000 }); }
    }
    window.WebSocket = Socket;
  });
  await page.route("**/*", async (route) => {
    const request = route.request(), url = new URL(request.url()), path = url.pathname, method = request.method();
    const json = (body, status = 200) => route.fulfill({ status, json: body });
    if (!path.startsWith("/api/")) {
      const file = path.startsWith("/assets/") ? join(dist, path) : join(dist, "index.html");
      try { return await route.fulfill({ body: await readFile(file), contentType: path.endsWith(".js") ? "text/javascript" : path.endsWith(".css") ? "text/css" : "text/html" }); }
      catch { return route.fulfill({ status: 404 }); }
    }
    const body = request.postDataJSON();
    calls.push({ path, method, body });
    if (path === "/api/browser-auth/session") return json(member ? { user } : { error: "Sign in." }, member ? 200 : 401);
    if (path === "/api/browser-auth/login") { member = true; return json({ user }); }
    if (path === "/api/browser-auth/logout") { member = false; return json({ ok: true }); }
    if (!member) return json({ error: "Sign in." }, 401);
    if (path === "/api/realtime/ticket") return failTicket ? json({ error: "Unavailable." }, 503) : json({ ticket: "test-ticket" });
    if (path === "/api/player/session") return json({ memberId: user.id });
    if (path === "/api/music/collections" && method === "GET") return json({ collections: exists ? [record(), ...(includeSecond ? [secondRecord()] : [])] : [], folders: [], invitations: [] });
    if (path === "/api/music/collections" && method === "POST") { title = body.title; rules = body.rules ?? null; exists = true; revision = 1; return json(record(), 201); }
    if (path === `/api/music/collections/${id}` && method === "GET") {
      if (detailGate) await detailGate;
      if (failDetail) return json({ error: "Playlist not found." }, 404);
      if (rules?.unsupported) return json({ error: "Invalid or unsupported smart playlist rules." }, 400);
      return json({ ...record(), entries: (rules ? [track.id] : entries).map((entryId, position) => ({ entryId, position, track })), collaborators: [], hasMore: false, entryTotal: rules ? 1 : entries.length, durationTotal: 10 });
    }
    if (path === `/api/music/collections/${secondId}` && method === "GET") {
      if (detailGate) await detailGate;
      return json({ ...secondRecord(), entries: [], collaborators: [], hasMore: false, entryTotal: 0, durationTotal: 0 });
    }
    if (path === `/api/music/collections/${id}` && method === "PATCH") {
      if (body.revision !== revision) return json({ error: "Playlist changed; reload." }, 409);
      if (body.action === "append") entries.push(entryIds[entries.length]);
      if (body.action === "reorder") entries = body.entryIds;
      if (body.action === "remove") entries = entries.filter((entry) => entry !== body.entryId);
      if (body.action === "update") { title = body.title ?? title; if (body.rules) rules = body.rules; }
      if (body.action === "delete") exists = false;
      revision++;
      return json({ id, revision });
    }
    if (path === "/api/music/library") return json({ tracks: [track], nextPage: null });
    if (path === "/api/music/preferences") return json({ likes: liked ? [trackId] : [], exclusions: [] });
    if (path === "/api/music/likes") return json({ tracks: liked ? [{ track }] : [] });
    if (path === `/api/music/likes/${trackId}`) { liked = method === "PUT"; return json({ ok: true }); }
    if (path === "/api/player/catalog") return json({ items: [item], total: 1, start: 0 });
    if (path === "/api/player/queue" && method === "POST") return json({
      context: { id: "00000000-0000-4000-8000-000000000006", total: 1, revision: 1, offset: 0, position: 0, shuffle: false },
      items: [{ ...item, queueId: "00000000-0000-4000-8000-000000000007" }],
    });
    return json({ error: "Unavailable." }, 404);
  });
  await page.goto("http://mint.test/login");
  assert.equal(calls.filter((call) => call.path === "/api/realtime/ticket").length, 0);
  await page.getByLabel("Email").fill(user.email);
  await page.getByLabel("Password").fill("correct-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.waitForURL("http://mint.test/app");
  await page.waitForFunction(() => window.sockets.length === 1);
  assert.match(await page.evaluate(() => window.sockets[0].url), /\/ws\?ticket=test-ticket$/);
  await page.getByRole("link", { name: "Your Library", exact: true }).first().click();
  const tracks = page.getByRole("list", { name: /^Songs in / }).locator(":scope > li");
  await page.getByRole("button", { name: "Create playlist" }).click();
  await page.getByLabel("Playlist name").fill("Renamed playlist");
  await page.getByLabel("Search for songs to add").fill("Test");
  await page.getByRole("button", { name: "Add Test song to playlist" }).click();
  await page.getByRole("heading", { name: "Renamed playlist" }).waitFor();
  await page.getByLabel("Search for songs to add").fill("Test");
  await page.getByRole("button", { name: "Add Test song again" }).click();
  await page.waitForFunction(() => document.querySelectorAll('[aria-label^="Songs in"] > li').length === 2);
  await tracks.nth(1).getByRole("button", { name: "Move Test song", exact: true }).press("ArrowUp");
  await tracks.first().getByRole("button", { name: "More options for Test song" }).click();
  await page.getByRole("menuitem", { name: "Remove from this playlist" }).click();
  await page.waitForFunction(() => document.querySelectorAll('[aria-label^="Songs in"] > li').length === 1);
  await tracks.first().getByRole("button", { name: "Save to Liked Songs" }).click();
  await page.getByText("Added to Liked Songs").waitFor();
  await page.getByRole("button", { name: "Play Renamed playlist" }).click();
  await page.waitForFunction(() => window.sockets.length === 1);
  await page.getByRole("link", { name: "Your Library", exact: true }).first().click();
  await page.getByRole("list", { name: "Your playlists" }).getByRole("link", { name: /^Liked Songs/ }).click();
  await page.getByRole("button", { name: "Play Liked Songs" }).click();
  await page.waitForTimeout(100);
  assert.ok(calls.some((call) => call.path === "/api/player/queue" && call.body?.collection?.kind === "native-liked"));
  await page.getByRole("list", { name: "Liked Songs" }).getByRole("button", { name: "Remove from Liked Songs" }).click();
  await page.getByText("Songs you like will appear here.", { exact: false }).waitFor();
  assert.equal(await page.getByRole("link", { name: /Download/ }).count(), 0);
  assert.ok(calls.some((call) => call.path === "/api/player/queue" && call.body?.collection?.kind === "playlist"));
  assert.ok(calls.some((call) => call.body?.action === "reorder" && call.body.entryIds.length === 2));
  assert.ok(calls.some((call) => call.method === "DELETE" && call.path.endsWith(trackId)));
  failDetail = true;
  await page.goto(`http://mint.test/app/collection/${id}`);
  await page.getByRole("alert").getByText("Playlist not found.").waitFor();
  failDetail = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await page.getByRole("heading", { name: "Renamed playlist" }).waitFor();
  includeSecond = true;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  const sidebar = page.locator("aside");
  await sidebar.getByRole("link", { name: "Second playlist" }).waitFor();
  let release;
  detailGate = new Promise((resolveGate) => { release = resolveGate; });
  await sidebar.getByRole("link", { name: "Second playlist" }).click();
  await page.getByText("Loading playlist…").waitFor();
  assert.equal(await page.getByRole("heading", { name: "Renamed playlist" }).count(), 0);
  release();
  detailGate = null;
  await page.getByRole("heading", { name: "Second playlist" }).waitFor();
  failDetail = true;
  detailGate = new Promise((resolveGate) => { release = resolveGate; });
  await sidebar.getByRole("link", { name: "Renamed playlist" }).click();
  await page.getByText("Loading playlist…").waitFor();
  assert.equal(await page.getByRole("heading", { name: "Second playlist" }).count(), 0);
  release();
  detailGate = null;
  await page.getByRole("alert").getByText("Playlist not found.").waitFor();
  assert.equal(await page.getByRole("heading", { name: "Second playlist" }).count(), 0);
  failDetail = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await page.getByRole("heading", { name: "Renamed playlist" }).waitFor();
  detailGate = new Promise((resolveGate) => { release = resolveGate; });
  const secondRequest = page.waitForRequest((request) => new URL(request.url()).pathname === `/api/music/collections/${secondId}`);
  const secondResponse = page.waitForResponse((response) => new URL(response.url()).pathname === `/api/music/collections/${secondId}`);
  await sidebar.getByRole("link", { name: "Second playlist" }).click();
  await secondRequest;
  detailGate = null;
  await sidebar.getByRole("link", { name: "Renamed playlist" }).click();
  await page.getByRole("heading", { name: "Renamed playlist" }).waitFor();
  release();
  await secondResponse;
  await page.waitForTimeout(50);
  assert.equal(await page.getByRole("heading", { name: "Second playlist" }).count(), 0);
  await page.getByRole("heading", { name: "Renamed playlist" }).waitFor();
  await page.goto("http://mint.test/app/settings");
  await page.getByRole("button", { name: "Sign out" }).click();
  await page.waitForURL("http://mint.test/");
  assert.equal(await page.evaluate(() => window.sockets[0].readyState), 3);
  const ticketCount = calls.filter((call) => call.path === "/api/realtime/ticket").length;
  await page.getByRole("link", { name: "Sign in", exact: true }).first().click();
  assert.equal(calls.filter((call) => call.path === "/api/realtime/ticket").length, ticketCount);
  await page.getByLabel("Email").fill(user.email);
  await page.getByLabel("Password").fill("correct-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.waitForURL("http://mint.test/app");
  await page.waitForFunction(() => window.sockets.length === 2);
  assert.equal(await page.evaluate(() => window.sockets[1].readyState), 1);
  await page.evaluate((user) => window.dispatchEvent(new CustomEvent("mint:authenticated", { detail: user })), user);
  await page.waitForFunction(() => window.sockets.length === 3);
  assert.equal(await page.evaluate(() => window.sockets[1].readyState), 3);
  failTicket = true;
  await page.evaluate((user) => window.dispatchEvent(new CustomEvent("mint:authenticated", { detail: user })), user);
  await page.waitForFunction(() => window.sockets[2].readyState === 3);
  await page.waitForTimeout(300);
  assert.equal(await page.evaluate(() => window.sockets.length), 3);
  failTicket = false;
  await page.waitForFunction(() => window.sockets.length === 4);
  await page.goto("http://mint.test/app/library");
  await page.getByRole("button", { name: "More options for Test song" }).first().click();
  await page.getByRole("menuitem", { name: "Save to Liked Songs" }).click();
  await page.getByText("Added to Liked Songs").waitFor();
  await page.getByRole("button", { name: "More options for Test song" }).first().click();
  await page.getByRole("menuitem", { name: "Remove from Liked Songs" }).waitFor();
  assert.equal(await page.getByRole("menuitem", { name: /radio|Download/i }).count(), 0);
  await page.getByRole("menuitem", { name: "Add to playlist…" }).click();
  await page.getByRole("dialog", { name: "Add to playlist" }).getByRole("button", { name: /Renamed playlist/ }).click();
  // The fixture playlist already has this song, so the picker asks before adding a duplicate.
  await page.getByText("Already in Renamed playlist").waitFor();
  await page.getByRole("button", { name: "Add anyway" }).click();
  await page.getByText("Added to Renamed playlist").waitFor();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("navigation", { name: "Main navigation" }).getByRole("link", { name: "Your Library" }).click();
  await page.getByRole("link", { name: /^Renamed playlist/ }).first().waitFor();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
  // Playlist tiles open the same menu from "⋯" (always shown on small screens) and right-click.
  await page.getByRole("button", { name: "More options for Renamed playlist" }).click();
  await page.getByRole("menuitem", { name: "Edit details" }).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole("menu").waitFor({ state: "detached" });
  // Smart playlists use the same page, with their own choices instead of adding songs.
  title = "Smart mix"; rules = { order: "artist", limit: 100 }; revision = 1;
  await page.goto(`http://mint.test/app/collection/${id}`);
  await page.getByRole("heading", { name: "Smart mix" }).waitFor();
  await page.getByRole("button", { name: "More options for Smart mix" }).first().click();
  await page.getByRole("menuitem", { name: "Choose what goes in" }).click();
  await page.getByRole("button", { name: "Newest first" }).click();
  await page.locator("summary", { hasText: "More" }).click();
  await page.getByLabel("Artist", { exact: true }).fill(" Test artist ");
  await page.getByLabel("Lowest BPM").fill("80.5");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await page.getByRole("dialog").waitFor({ state: "detached" });
  assert.ok(calls.some((call) => call.method === "PATCH" && call.body?.rules?.artist === "Test artist" &&
    call.body.rules.minBpm === 80.5 && call.body.rules.order === "newest" && call.body.revision === 1));
  assert.equal(await page.getByLabel("Search for songs to add").count(), 0);
  await page.getByRole("button", { name: "Play Smart mix" }).first().click();
  const selectedQueue = page.waitForRequest((request) => new URL(request.url()).pathname === "/api/player/queue" && request.postDataJSON()?.trackId === trackId);
  await page.getByRole("button", { name: "Play Test song" }).click();
  await selectedQueue;
  assert.ok(calls.some((call) => call.path === "/api/player/queue" && call.body?.collection?.id === id && call.body?.trackId === trackId && call.body?.occurrenceId === trackId));
  await page.getByRole("link", { name: "Your Library", exact: true }).first().click();
  await page.getByRole("link", { name: "Smart mix" }).first().waitFor();
  rules = { ...rules, unsupported: true };
  await page.getByRole("link", { name: "Smart mix" }).first().click();
  await page.getByRole("alert").getByText("Invalid or unsupported smart playlist rules.").waitFor();
  rules = null;
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByRole("link", { name: "Your Library", exact: true }).first().click();
  const created = page.waitForRequest((request) => request.method() === "POST" && new URL(request.url()).pathname === "/api/music/collections");
  await page.getByRole("button", { name: "Create a new playlist" }).click();
  await page.getByLabel("Search for songs to add").fill("Test");
  await page.getByRole("button", { name: "Add Test song to playlist" }).click();
  assert.equal((await created).postDataJSON().title, "My Playlist #1");
  await page.waitForURL(`http://mint.test/app/collection/${id}`);
  await page.getByRole("heading", { name: "My Playlist #1" }).waitFor();
  assert.deepEqual(errors, []);
  await context.close();
  console.log("Static collections browser test passed.");
} finally {
  await browser.close();
}
