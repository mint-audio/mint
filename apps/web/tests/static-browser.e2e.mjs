import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// This isolated fixture exercises the browser shell. Real Rust API integration is a separate check.
const playwrightModule = process.env.MINT_E2E_PLAYWRIGHT;
if (!playwrightModule) throw new Error("Set MINT_E2E_PLAYWRIGHT to a Playwright index.mjs installed outside the runtime image.");
const { chromium } = await import(pathToFileURL(resolve(playwrightModule)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const browserOutput = process.env.MINT_E2E_STATIC_DIR ? resolve(process.env.MINT_E2E_STATIC_DIR) : join(web, "dist");
const trackId = "00000000-0000-4000-8000-000000000101";
const queueId = "00000000-0000-4000-8000-000000000102";
const entryId = "00000000-0000-4000-8000-000000000103";
const user = { id: "00000000-0000-4000-8000-000000000001", name: "Browser Listener",
  email: "listener@example.test", role: "user", status: "active" };
const track = { id: trackId, type: "track", title: "Browser Song", artist: "Fixture Artist", album: "Fixture Album",
  albumId: "al_fixture", duration: 15_000 };
const queue = { context: { id: queueId, total: 1, revision: 1, offset: 0, position: 0, shuffle: false },
  items: [{ ...track, queueId: entryId }] };
const homeAlbum = { kind: "album", id: "al_fixture", title: "Fixture Album", subtitle: "Fixture Artist", imageUrl: null,
  href: "/app/library/albums/al_fixture?type=track" };
const homePayload = {
  quickPicks: [{ kind: "liked", id: "liked", title: "Liked Songs", subtitle: null, imageUrl: null, href: "/app/collection?tab=likes" }, homeAlbum,
    { kind: "ytArtist", id: "UCabcdefghijklmnopqrstuv", title: "Catalog Artist", subtitle: "Artist", imageUrl: null, href: "/app/artist/UCabcdefghijklmnopqrstuv" },
    { kind: "playlist", id: "not-valid", title: "Dropped Tile", subtitle: null, imageUrl: null, href: "/app" }],
  shelves: [
    { id: "recently-added", title: "Recently added", subtitle: null, kind: "cards", items: [homeAlbum] },
    { id: "liked-recent", title: "Recently liked", subtitle: null, kind: "songs", items: [{ kind: "song", trackId, videoId: null,
      title: "Browser Song", artist: "Fixture Artist", album: "Fixture Album", imageUrl: null, artistId: null, albumId: null, importable: false,
      library: { trackId, stage: "ready", progress: 1 }, context: {} }] },
  ],
};
const requests = [];
const cobaltCalls = [];
const verifiedSource = { music_video_type: "MUSIC_VIDEO_TYPE_ATV", duration_seconds: 180,
  artist_ids: ["UCabcdefghijklmnopqrstuv"] };
const providerSongs = [
  { key: "ytmusic:song:Abcdefghi_1", provider_id: "Abcdefghi_1", title: "Imported Sky", artist: "Fixture Artist", album: null, ...verifiedSource },
  { key: "ytmusic:song:Abcdefghi_2", provider_id: "Abcdefghi_2", title: "Empty Source", artist: "Fixture Artist", album: null, ...verifiedSource },
  { key: "ytmusic:song:Abcdefghi_3", provider_id: "Abcdefghi_3", title: "Unverified Signal", artist: "Fixture Artist", album: null },
  { key: "ytmusic:song:Abcdefghi_4", provider_id: "Abcdefghi_4", title: "Slow Import", artist: "Fixture Artist", album: null, ...verifiedSource, music_video_type: "MUSIC_VIDEO_TYPE_OMV" },
];
const importedId = "00000000-0000-4000-8000-000000000201";
const failedId = "00000000-0000-4000-8000-000000000202";
const slowId = "00000000-0000-4000-8000-000000000203";
const statusChecks = new Map();
const importedTrack = { ...track, id: importedId, title: "Imported Sky" };
const localDeviceId = "00000000-0000-4000-8000-000000000104";
const remoteDeviceId = "00000000-0000-4000-8000-000000000105";
const moveId = "00000000-0000-4000-8000-000000000106";
let localState, moveConfirmed = false, remoteName = "Fixture phone", remoteRemoved = false;
const rate = 8000, samples = rate * 15, wav = Buffer.alloc(44 + samples * 2);
wav.write("RIFF", 0); wav.writeUInt32LE(wav.length - 8, 4); wav.write("WAVEfmt ", 8);
wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22);
wav.writeUInt32LE(rate, 24); wav.writeUInt32LE(rate * 2, 28); wav.writeUInt16LE(2, 32);
wav.writeUInt16LE(16, 34); wav.write("data", 36); wav.writeUInt32LE(samples * 2, 40);

function reply(response, status, body, extra = {}) {
  response.writeHead(status, { "content-type": "application/json", "cache-control": "no-store", ...extra });
  response.end(JSON.stringify(body));
}

async function bodyOf(request) {
  let body = "";
  for await (const chunk of request) {
    body += chunk;
    if (body.length > 10_000) throw new Error("fixture request too large");
  }
  return JSON.parse(body || "{}");
}

const server = createServer(async (request, response) => {
  try {
    const url = new URL(request.url, `http://${request.headers.host}`);
    const path = url.pathname;
    const member = request.headers.cookie?.split(";").some((cookie) => cookie.trim() === "mint_fixture=approved");
    if (path.startsWith("/api/")) {
      requests.push({ path, method: request.method, query: url.searchParams.toString() });
      if (request.method !== "GET" && request.headers.origin !== url.origin) return reply(response, 403, { error: "Origin not allowed." });
      if (path === "/api/browser-auth/login") {
        const body = await bodyOf(request);
        if (body.email !== user.email || body.password !== "correct-password") return reply(response, 401, { error: "Wrong email or password." });
        return reply(response, 200, { user }, { "set-cookie": "mint_fixture=approved; Path=/; HttpOnly; SameSite=Lax" });
      }
      if (path === "/api/browser-auth/session") return reply(response, member ? 200 : 401, member ? { user } : { error: "Sign in." });
      if (path === "/api/browser-auth/logout") return reply(response, 200, { ok: true }, { "set-cookie": "mint_fixture=; Path=/; HttpOnly; Max-Age=0; SameSite=Lax" });
      if (path === "/api/library") return reply(response, 200, { tracks: [], nextCursor: null });
      if (!member) return reply(response, 401, { error: "Sign in." });
      if (path === "/api/player/session") return reply(response, 200, { memberId: user.id });
      if (path === `/api/player/analysis/${trackId}` || path === `/api/player/analysis/${importedId}`) return reply(response, 200, { result: null });
      if (path === "/api/devices" && request.method === "POST") {
        localState = (await bodyOf(request)).state;
        return reply(response, 201, { id: localDeviceId, token: "fixture-receiver-secret" });
      }
      if (path === "/api/devices" && request.method === "GET") {
        const view = (id, name, state) => ({ id, name, kind: id === localDeviceId ? "web" : "native", online: true,
          lastSeenAt: new Date().toISOString(), state: { ...state, queueLength: state.queueContext?.total ?? state.queue?.length ?? 0 } });
        const empty = { playing: false, time: 0, duration: 0, volume: 50, trackId: null, queue: [], currentIndex: 0, shuffle: false, repeat: 0 };
        return reply(response, 200, [...(localState ? [view(localDeviceId, "Web player", localState)] : []), ...(!remoteRemoved ? [view(remoteDeviceId, remoteName, empty)] : [])]);
      }
      if (path === `/api/devices/${localDeviceId}/poll`) {
        const { state } = await bodyOf(request);
        localState = { ...localState, ...state };
        return reply(response, 200, { command: null });
      }
      if (path === `/api/devices/${localDeviceId}/disconnect`) return reply(response, 200, { ok: true });
      if (path === `/api/devices/${remoteDeviceId}/rename`) { remoteName = (await bodyOf(request)).name.trim(); return reply(response, 200, { ok: true }); }
      if (path === `/api/devices/${remoteDeviceId}/revoke`) { remoteRemoved = true; return reply(response, 200, { ok: true }); }
      if (path === `/api/devices/${localDeviceId}/handoff`) {
        const input = await bodyOf(request);
        assert.equal(input.destinationId, remoteDeviceId);
        if (!input.state.playing) return reply(response, 202, { id: moveId, expiresAt: new Date().toISOString() }); // Idle players get the same queue.
        return reply(response, 202, { id: moveId, expiresAt: new Date(Date.now() + 10_000).toISOString() });
      }
      if (path === `/api/devices/commands/${moveId}`) return reply(response, 200, { status: moveConfirmed ? "succeeded" : "delivered" });
      if (path === "/api/player/catalog") {
        const items = (url.searchParams.get("type") ?? "track") === "track" ? [track] : [];
        return reply(response, 200, { items, total: items.length, start: 0 });
      }
      if (path === "/api/music/home") return reply(response, 200, homePayload);
      if (path === "/api/music/catalog/search") return reply(response, 200, { source: "ytmusic",
        results: url.searchParams.get("kind") === "song" ? providerSongs : [], has_more: false,
        ...(url.searchParams.get("q") === "Importd Sky" ? { corrected: "Imported Sky" } : {}) });
      if (path === "/api/music/acquisition/cobalt" && request.method === "POST") {
        const input = await bodyOf(request);
        cobaltCalls.push(input);
        assert.deepEqual(Object.keys(input).sort(), ["query", "videoId"]);
        const failed = input.videoId === "Abcdefghi_2";
        return reply(response, 200, { trackId: failed ? failedId : input.videoId === "Abcdefghi_4" ? slowId : importedId,
          stage: failed ? "failed" : "downloading", needsQueue: !failed });
      }
      if (path.startsWith("/api/music/acquisition/cobalt/")) {
        const id = path.split("/").at(-1);
        const count = (statusChecks.get(id) ?? 0) + 1;
        statusChecks.set(id, count);
        const failed = id === failedId;
        return reply(response, 200, { trackId: id, stage: failed ? "failed" : id === slowId || count === 1 ? "downloading" : "ready",
          progress: failed ? 0 : count === 1 ? 0.4 : 1, error: failed ? "Demo returned no audio." : null, detail: null });
      }
      if (path === "/api/player/items") {
        const input = await bodyOf(request);
        assert.ok(input.ids.every((id) => id === importedId || id === trackId));
        return reply(response, 200, { items: input.ids.map((id) => id === importedId ? importedTrack : track) });
      }
      if (path === "/api/player/queue" || path === `/api/player/queue/${queueId}`) return reply(response, 200, queue);
      if (path === `/api/player/audio/${trackId}` || path === `/api/player/audio/${importedId}`) {
        const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? "");
        const start = range ? Number(range[1]) : 0;
        const end = range && range[2] ? Math.min(Number(range[2]), wav.length - 1) : wav.length - 1;
        if (start > end || start >= wav.length) {
          response.writeHead(416, { "content-range": `bytes */${wav.length}` }); return response.end();
        }
        response.writeHead(range ? 206 : 200, {
          "content-type": "audio/wav", "content-length": end - start + 1, "accept-ranges": "bytes",
          ...(range ? { "content-range": `bytes ${start}-${end}/${wav.length}` } : {}),
        });
        return response.end(wav.subarray(start, end + 1));
      }
      return reply(response, 404, { error: "Fixture route unavailable." });
    }
    if (path.startsWith("/assets/")) {
      const match = /^\/assets\/(app-[A-Za-z0-9]+\.(js|css))$/.exec(path);
      if (!match) { response.writeHead(404); return response.end(); }
      try {
        const asset = await readFile(join(browserOutput, "assets", match[1]));
        response.writeHead(200, { "content-type": match[2] === "js" ? "text/javascript" : "text/css" });
        return response.end(asset);
      } catch { response.writeHead(404); return response.end(); }
    }
    const index = await readFile(join(browserOutput, "index.html"));
    response.writeHead(200, { "content-type": "text/html" }); return response.end(index);
  } catch (error) {
    console.error(error);
    response.writeHead(500); response.end();
  }
});

await new Promise((resolveListen) => server.listen(0, "127.0.0.1", resolveListen));
const address = server.address();
assert.ok(address && typeof address === "object");
const origin = `http://127.0.0.1:${address.port}`;
let browser;
try {
  browser = await chromium.launch({ headless: true, executablePath: process.env.MINT_E2E_CHROMIUM, args: ["--mute-audio"] });
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await context.newPage();
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));

  await page.goto(`${origin}/app/library`);
  await page.waitForURL(/\/login\?next=/);
  await page.getByLabel("Email").fill(user.email);
  await page.getByLabel("Password").fill("incorrect");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.getByRole("alert").getByText("Wrong email or password.").waitFor();
  await page.getByLabel("Password").fill("correct-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.waitForURL(/\/app\/library$/);
  await page.getByRole("heading", { name: "All music" }).waitFor();
  await page.locator('[data-player-mounted="ready"]').waitFor({ state: "attached" });
  const noSavedSearch = async () => {
    assert.equal(await page.getByText(/save a search|saved search/i).count(), 0);
    assert.equal(await page.getByRole("button", { name: /save search/i }).count(), 0);
  };
  await noSavedSearch();
  const cookie = (await context.cookies()).find((value) => value.name === "mint_fixture");
  assert.equal(cookie?.httpOnly, true);

  await page.getByRole("button", { name: "Play Browser Song" }).first().click();
  await page.waitForFunction(() => {
    const audio = document.querySelector("#mint-browser-audio");
    return audio && !audio.paused && audio.currentTime > 0;
  });
  await page.evaluate(() => { window.originalAudio = document.querySelector("#mint-browser-audio"); });
  await page.getByRole("link", { name: "Search", exact: true }).first().click();
  await page.waitForURL(/\/app\/search$/);
  await page.getByRole("searchbox", { name: "Search songs, artists or albums" }).fill("Browser");
  await page.getByRole("button", { name: "Add Imported Sky to library" }).waitFor();
  await noSavedSearch();
  const skyRow = page.getByRole("button", { name: "Add Imported Sky to library" }).locator("xpath=ancestor::li[1]");
  await skyRow.getByRole("button", { name: "Save to Liked Songs" }).waitFor({ state: "attached" });
  await skyRow.getByRole("button", { name: "More options for Imported Sky" }).click();
  await page.getByRole("menu", { name: "Actions for Imported Sky" }).getByRole("menuitem", { name: "Add to playlist…" }).waitFor();
  await page.keyboard.press("Escape");
  assert.equal(requests.some(({ path }) => path.startsWith("/api/music/search/requests")), false);
  await page.getByRole("button", { name: "Play Browser Song" }).first().waitFor();
  assert.equal(await page.evaluate(() => window.originalAudio === document.querySelector("#mint-browser-audio")), true);
  assert.equal(await page.evaluate(() => !document.querySelector("#mint-browser-audio").paused), true);

  const search = page.getByRole("searchbox", { name: "Search songs, artists or albums" });
  // A misspelling offers the better one; a few letters offer the names already found.
  await search.fill("Importd Sky");
  await page.getByText("Did you mean").getByRole("button", { name: "Imported Sky" }).click();
  assert.equal(await search.inputValue(), "Imported Sky");
  await page.getByText("Did you mean").waitFor({ state: "detached" });
  await search.fill("impor");
  await page.getByRole("list", { name: "Suggestions" }).getByRole("button", { name: "Imported Sky" }).waitFor();
  if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT });
  await page.getByRole("list", { name: "Suggestions" }).getByRole("button", { name: "Imported Sky" }).click();
  assert.equal(await search.inputValue(), "Imported Sky");
  const top = page.getByRole("region", { name: "Top result" });
  // Play on a song that isn't in the library adds it once and starts it as soon as it's ready.
  await top.getByRole("button", { name: "Play Imported Sky" }).evaluate((button) => {
    button.click(); button.click();
  });
  await page.waitForFunction((id) => {
    const audio = document.querySelector("#mint-browser-audio");
    return audio && audio.src.includes(id) && !audio.paused && audio.currentTime > 0;
  }, importedId);
  assert.deepEqual(cobaltCalls, [{ query: "Imported Sky", videoId: "Abcdefghi_1" }]);
  await top.getByRole("img", { name: "Imported Sky is in your library" }).waitFor();
  assert.equal(await page.evaluate(() => window.originalAudio === document.querySelector("#mint-browser-audio")), true);
  await page.getByRole("button", { name: "Play Browser Song" }).first().click();
  await page.getByRole("button", { name: "Add Empty Source to library" }).click();
  await page.getByRole("alert").getByText("Couldn’t add “Empty Source”.").waitFor();
  await page.getByRole("button", { name: "Retry adding Empty Source" }).waitFor();
  await page.getByRole("alert").getByRole("button", { name: "Dismiss notification" }).click();
  assert.equal(await page.getByRole("button", { name: "Unverified Signal is not available" }).isDisabled(), true);
  assert.equal(await page.getByRole("button", { name: "Add Unverified Signal to library" }).count(), 0);
  assert.equal(await page.getByText(/Importing|Import without|Unverified source|Only verified/).count(), 0);

  // A delayed provider response cannot replace the source selection from the newer query.
  let releaseSearch;
  let sawDelayed;
  const delayedStarted = new Promise((done) => { sawDelayed = done; });
  const delayedGate = new Promise((done) => { releaseSearch = done; });
  await page.route("**/api/music/catalog/search?**", async (route) => {
    const url = new URL(route.request().url());
    if (url.searchParams.get("q") !== "Old source") return route.continue();
    sawDelayed();
    await delayedGate;
    await route.fulfill({ json: { source: "ytmusic", results: url.searchParams.get("kind") === "song"
      ? [{ ...providerSongs[0], title: "Stale source" }] : [], has_more: false } }).catch(() => {});
  });
  await search.fill("Old source");
  await delayedStarted;
  await search.fill("New source");
  await page.getByRole("button", { name: "Play Imported Sky" }).waitFor();
  releaseSearch();
  await page.unroute("**/api/music/catalog/search?**");
  assert.equal(await page.getByText("Stale source", { exact: true }).count(), 0);
  // An official music video (OMV) is official audio too; adding keeps going while the member browses elsewhere.
  await page.getByRole("button", { name: "Add Slow Import to library" }).click();
  await page.getByRole("progressbar", { name: "Adding Slow Import" }).waitFor();
  await page.getByText("Adding 1 song…").first().waitFor();
  await page.getByRole("link", { name: "Home", exact: true }).first().click();
  const quickPicks = page.getByRole("region", { name: "Quick picks" });
  await quickPicks.getByRole("link", { name: "Fixture Album" }).waitFor();
  await page.getByRole("main").getByRole("link", { name: /Liked Songs/ }).first().waitFor();
  assert.equal(await page.getByText("Dropped Tile").count(), 0);
  assert.equal(await quickPicks.getByRole("button", { name: "Play Catalog Artist" }).count(), 0);
  const recent = page.getByRole("region", { name: "Recently added" });
  await recent.getByRole("link", { name: "Fixture Album" }).waitFor();
  await recent.getByRole("link", { name: "Show all: Recently added" }).waitFor();
  await page.getByRole("region", { name: "Recently liked" }).getByRole("button", { name: "Play Browser Song" }).waitFor();
  assert.equal(await page.getByText(/not available in this browser yet/).count(), 0);
  const queueOpens = requests.filter(({ path, method }) => path === "/api/player/queue" && method === "POST").length;
  await quickPicks.getByRole("listitem").filter({ hasText: "Fixture Album" }).hover();
  await quickPicks.getByRole("button", { name: "Play Fixture Album" }).click();
  for (let attempt = 0; attempt < 50 && requests.filter(({ path, method }) => path === "/api/player/queue" && method === "POST").length === queueOpens; attempt++) {
    await new Promise((resolveWait) => setTimeout(resolveWait, 100));
  }
  assert.ok(requests.filter(({ path, method }) => path === "/api/player/queue" && method === "POST").length > queueOpens);
  await page.waitForFunction(() => !document.querySelector("#mint-browser-audio").paused);
  const checksAtNavigation = statusChecks.get(slowId);
  await page.getByText("Adding 1 song…").first().waitFor();
  await new Promise((done) => setTimeout(done, 2200));
  assert.ok(statusChecks.get(slowId) > checksAtNavigation);

  for (let attempt = 0; attempt < 50 && !localState?.playing; attempt++) await new Promise((resolveWait) => setTimeout(resolveWait, 100));
  assert.equal(localState?.playing, true);
  await page.getByRole("button", { name: "Devices", exact: true }).first().click();
  await page.getByRole("button", { name: /^Fixture phone/ }).click();
  await page.getByRole("status", { name: "Waiting for Fixture phone" }).waitFor();
  assert.equal(await page.evaluate(() => !document.querySelector("#mint-browser-audio").paused), true);
  moveConfirmed = true;
  await page.getByText("Playing on Fixture phone").waitFor();
  assert.equal(await page.evaluate(() => document.querySelector("#mint-browser-audio").paused), true);
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.getByRole("link", { name: "Playback & sound" }).click();
  await page.getByText("Original audio is streamed unchanged.").waitFor();
  await page.getByRole("link", { name: /^Devices/ }).click();
  await page.getByRole("button", { name: "Rename Fixture phone" }).click();
  await page.getByLabel("Name for Fixture phone").fill("Kitchen phone");
  await page.getByRole("button", { name: "Save name" }).click();
  await page.getByText("Device renamed").waitFor();
  await page.getByRole("button", { name: "Disconnect", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Disconnect" }).click();
  await page.getByText("Disconnected Kitchen phone").waitFor();
  await page.getByRole("link", { name: "Account", exact: true }).click();
  await page.getByRole("button", { name: "Sign out" }).click();
  await page.waitForURL(`${origin}/`);
  assert.equal((await context.cookies()).some((value) => value.name === "mint_fixture"), false);
  await page.goto(`${origin}/app/library`);
  await page.waitForURL(/\/login\?next=/);

  const mobile = await browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true });
  const mobilePage = await mobile.newPage();
  await mobilePage.goto(`${origin}/login?next=${encodeURIComponent("https://evil.example/app")}`);
  await mobilePage.getByLabel("Email").fill(user.email);
  await mobilePage.getByLabel("Password").fill("correct-password");
  await mobilePage.getByRole("button", { name: "Sign in", exact: true }).click();
  await mobilePage.waitForURL(`${origin}/app`);
  const mobilePicks = mobilePage.getByRole("region", { name: "Quick picks" });
  await mobilePicks.getByRole("link", { name: "Fixture Album" }).waitFor();
  const [first, second] = await mobilePicks.getByRole("listitem").evaluateAll((items) => items.slice(0, 2).map((item) => item.getBoundingClientRect().top));
  assert.equal(first, second, "quick picks sit two to a row on mobile");
  assert.equal(await mobilePage.evaluate(() => document.documentElement.scrollWidth > window.innerWidth), false);
  await mobilePage.getByRole("navigation", { name: "Main navigation" }).getByRole("link", { name: "Search" }).click();
  await mobilePage.getByRole("searchbox", { name: "Search songs, artists or albums" }).waitFor();
  await mobilePage.getByRole("searchbox").fill("Empty Source");
  await mobilePage.getByRole("button", { name: "Add Empty Source to library" }).click();
  await mobilePage.getByRole("alert").getByText("Couldn’t add “Empty Source”.").waitFor();
  assert.equal(await mobilePage.evaluate(() => document.documentElement.scrollWidth > window.innerWidth), false);
  await mobile.close();

  assert.ok(requests.some(({ path, method }) => path === "/api/player/queue" && method === "POST"));
  assert.ok(requests.some(({ path }) => path === `/api/player/audio/${trackId}`));
  assert.ok(requests.some(({ path, query }) => path === "/api/player/catalog" && query.includes("q=Browser")));
  assert.ok(requests.some(({ path, method }) => path === "/api/browser-auth/logout" && method === "POST"));
  assert.equal(requests.some(({ path }) => path === "/api/music/search"), false);
  assert.ok(requests.some(({ path }) => path === `/api/devices/${localDeviceId}/poll`));
  assert.deepEqual(pageErrors, []);
  await context.close();
  console.log("Static browser fixture passed: login, unified search/import/progress/failure/races, queue/audio, navigation and logout (desktop/mobile).");
} finally {
  await browser?.close();
  await new Promise((resolveClose, reject) => server.close((error) => error ? reject(error) : resolveClose()));
}
