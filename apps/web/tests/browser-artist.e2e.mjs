import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

// The unified artist page against fixture APIs: linked library artist, library-only artist and catalog artist.
const modulePath = process.env.MINT_E2E_PLAYWRIGHT;
if (!modulePath) throw new Error("Set MINT_E2E_PLAYWRIGHT to the Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(modulePath)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(web, "src");
const bundle = await build({
  absWorkingDir: web, bundle: true, write: false, format: "esm", platform: "browser", jsx: "automatic",
  stdin: { contents: `import React from "react"; import { createRoot } from "react-dom/client";
    import { BrowserArtistPage, LibraryArtistPage } from "./artist-page"; import { ImportStore } from "./import-store";
    import { ImportStoreContext } from "./imports"; import { usePathname } from "./navigation"; import { ToastProvider } from "@/components/ui/toast";
    const store = new ImportStore({ play: (items) => window.played.push(items.map((item) => item.id)), append: () => undefined });
    function Page() {
      const path = usePathname(), id = decodeURIComponent(path.split("/").pop());
      return path.startsWith("/app/library/artists/") ? <LibraryArtistPage key={id} id={id} /> : <BrowserArtistPage key={id} id={id} />;
    }
    createRoot(document.getElementById("root")).render(<ToastProvider><ImportStoreContext.Provider value={store}><Page /></ImportStoreContext.Provider></ToastProvider>);`,
  resolveDir: join(source, "browser"), loader: "jsx" },
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  plugins: [{
    name: "test-player",
    setup(builder) {
      builder.onResolve({ filter: /(^\.\/player|components\/app\/player)$/ }, () => ({ path: "player", namespace: "test" }));
      builder.onLoad({ filter: /.*/, namespace: "test" }, () => ({
        contents: `const player = { ready: true, busy: false, state: { track: null }, menu: () => undefined,
          command: (command) => { window.playCommands.push(command); } };
          export const usePlayer = () => player; export const TrackMenuButton = () => null;`, loader: "js",
      }));
    },
  }],
});

const LINKED = "UCabcdefghijklmnopqrstuv", RELATED = "UCrelatedrelatedrelated1";
const playerId = (name) => `ar_${Buffer.from(name).toString("base64url")}`;
const linkedLibrary = playerId("Linked Artist"), localOnly = playerId("Local Only");
const uuid = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const video = (n) => `Vid${String(n).padStart(8, "0")}`;
const song = (n) => ({ source: "ytmusic", kind: "song", provider_id: video(n), title: `Song ${n}`, artist: "Linked Artist",
  album: n % 2 ? "Odd Album" : "Even Album", thumbnail_url: null, video_id: video(n), duration_seconds: 180, artist_ids: [LINKED],
  music_video_type: "MUSIC_VIDEO_TYPE_ATV", importable: true, library: null });
const album = (id, title, type, year) => ({ source: "ytmusic", kind: "album", provider_id: id, title, artist: null, album: null, year, album_type: type });
const artistBody = { source: "ytmusic", browse_id: LINKED, name: "Linked Artist", thumbnail_url: null, complete: false, items: [
  ...[1, 2, 3, 4, 5].map(song), album("MPREb_record1", "Owned Record", "album", "2024"), album("MPREb_single1", "New Single", "single", "2026"),
  { source: "ytmusic", kind: "artist", provider_id: RELATED, title: "Related Artist", artist: null, album: null },
] };
const libraryTracks = { [linkedLibrary]: [1, 2].map((n) => ({ id: uuid(n), type: "track", title: `Library Song ${n}`, artist: "Linked Artist", album: "Owned Record" })),
  [localOnly]: [3, 4, 5].map((n) => ({ id: uuid(n), type: "track", title: `Local Song ${n}`, artist: "Local Only", album: "Home Tapes" })) };
const libraryAlbums = { [linkedLibrary]: [{ id: "al_owned", type: "album", title: "Owned Record" }], [localOnly]: [{ id: "al_tapes", type: "album", title: "Home Tapes" }] };
// Optional compiled stylesheet (e.g. the static build's app CSS) enables the narrow-viewport layout check.
const css = process.env.MINT_E2E_CSS ? await readFile(process.env.MINT_E2E_CSS, "utf8") : null;
let songsFailures = 0;
const calls = [];
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.addInitScript(() => { window.playCommands = []; window.played = []; });
  await page.route("**/*", async (route) => {
    const request = route.request(), url = new URL(request.url()), path = url.pathname;
    const json = (body, status = 200) => route.fulfill({ json: body, status });
    if (path === "/test.js") return route.fulfill({ contentType: "text/javascript", body: bundle.outputFiles[0].text });
    if (path === "/test.css") return route.fulfill({ contentType: "text/css", body: css ?? "" });
    if (!path.startsWith("/api/")) return route.fulfill({ contentType: "text/html", body: `${css ? '<link rel="stylesheet" href="/test.css">' : ""}<main class="listening-content"><div id="root"></div></main><script type="module" src="/test.js"></script>` });
    calls.push({ path, query: url.search, method: request.method(), body: request.postData() });
    if (path === "/api/music/library/artist-link") return json({ browseId: url.searchParams.get("name") === "Linked Artist" ? LINKED : null });
    if (path === `/api/music/catalog/ytmusic/artist/${LINKED}`) return json(artistBody);
    if (path === `/api/music/catalog/ytmusic/artist/${LINKED}/songs`) {
      if (songsFailures > 0) { songsFailures--; return json({ error: "unavailable" }, 503); }
      return json({ source: "ytmusic", browse_id: LINKED, name: "Linked Artist", songs_browse_id: "VLOLAK5uy_fixture1234", complete: true,
        songs: Array.from({ length: 120 }, (_, index) => song(index + 1)) });
    }
    if (path === "/api/player/catalog") {
      const id = url.searchParams.get("id"), type = url.searchParams.get("type");
      const items = type === "artist" ? (libraryTracks[id] ? [{ id, type: "artist", title: id === localOnly ? "Local Only" : "Linked Artist", thumb: "/api/artwork/x?variant=artist" }] : [])
        : type === "album" ? libraryAlbums[id] ?? [] : libraryTracks[id] ?? [];
      return json({ items, total: items.length, start: 0 });
    }
    if (path === "/api/music/acquisition/cobalt") return json({ trackId: uuid(900), stage: "downloading", needsQueue: true });
    if (path.startsWith("/api/music/acquisition/cobalt/")) return json({ trackId: uuid(900), stage: "downloading", progress: 0.2, error: null, detail: null });
    return json({ error: "Unexpected request." }, 404);
  });

  // A linked library artist renders the full catalog artist page in place.
  const linkedUrl = `http://mint.test/app/library/artists/${linkedLibrary}?type=album`;
  await page.goto(linkedUrl);
  await page.getByRole("heading", { level: 1, name: "Linked Artist" }).waitFor();
  assert.equal(page.url(), linkedUrl);
  const section = (name) => page.getByRole("region", { name });
  const popular = section("Popular");
  assert.equal(await popular.getByRole("listitem").count(), 5);
  await popular.getByRole("button", { name: "See more" }).click();
  assert.equal(await popular.getByRole("listitem").count(), 10);
  await section("In your library").getByText("Library Song 1").waitFor();
  await page.getByRole("link", { name: /In your library · 2 songs/ }).waitFor();
  const all = section("All songs");
  await all.getByText("Showing 50 of 120 songs").waitFor();
  assert.equal(await all.getByRole("listitem").count(), 50);
  await all.getByRole("button", { name: "Show more" }).click();
  assert.equal(await all.getByRole("listitem").count(), 100);
  await all.getByRole("button", { name: "Show more" }).click();
  await all.getByText("Showing 120 of 120 songs").waitFor();
  assert.equal(await all.getByRole("button", { name: "Show more" }).count(), 0);
  await all.getByRole("searchbox", { name: "Search in artist" }).fill("song 11 odd");
  assert.deepEqual(await all.getByRole("listitem").locator("p.font-semibold").allTextContents(),
    ["Song 11", "Song 111", "Song 113", "Song 115", "Song 117", "Song 119"]);
  await all.getByRole("button", { name: "Play Song 113" }).click();
  for (let attempt = 0; attempt < 50 && !calls.some((call) => call.path === "/api/music/acquisition/cobalt"); attempt++) await page.waitForTimeout(50);
  const admission = calls.find((call) => call.path === "/api/music/acquisition/cobalt");
  assert.deepEqual(JSON.parse(admission.body), { artistId: LINKED, videoId: video(113) });
  await all.getByRole("button", { name: "Clear search" }).click();
  await all.getByText("Showing 50 of 120 songs").waitFor();
  const releases = section("Albums & singles");
  assert.equal(await releases.getByRole("listitem").count(), 2);
  await releases.getByRole("button", { name: "Singles & EPs" }).click();
  assert.equal(await releases.getByRole("listitem").count(), 1);
  await releases.getByText("Single · 2026").waitFor();
  await releases.getByRole("button", { name: "Albums" }).click();
  await releases.getByText(", in your library").waitFor();
  assert.equal(await section("Fans also like").getByRole("link", { name: /Related Artist/ }).getAttribute("href"), `/app/artist/${RELATED}`);

  // An artist only in the library keeps the same layout, fed by library data alone.
  await page.goto(`http://mint.test/app/library/artists/${localOnly}`);
  await page.getByRole("heading", { level: 1, name: "Local Only" }).waitFor();
  assert.equal(await section("All songs").getByRole("listitem").count(), 3);
  assert.equal(await section("All songs").getByRole("button", { name: "Save to Liked Songs" }).count(), 3);
  assert.equal(await section("Albums").getByRole("link", { name: /Home Tapes/ }).getAttribute("href"), "/app/library/albums/al_tapes?type=track");
  assert.equal(await page.getByRole("region", { name: "Popular" }).count(), 0);
  await page.getByRole("button", { name: "Shuffle Local Only" }).click();
  assert.deepEqual(await page.evaluate(() => window.playCommands.at(-1)), { action: "collection", collection: { kind: "artist", id: localOnly }, shuffle: true });
  assert.ok(!calls.some((call) => call.path.startsWith("/api/music/catalog/") && call.query.includes("Local")));

  // Catalog artists find their library copy by name, and a failed songs list can be retried.
  songsFailures = 1;
  await page.goto(`http://mint.test/app/artist/${LINKED}`);
  await page.getByRole("heading", { level: 1, name: "Linked Artist" }).waitFor();
  await section("All songs").getByRole("alert").waitFor();
  await section("All songs").getByRole("button", { name: "Try again" }).click();
  await section("All songs").getByText("Showing 50 of 120 songs").waitFor();
  await section("In your library").getByText("Library Song 2").waitFor();
  assert.ok(calls.some((call) => call.path === "/api/player/catalog" && call.query.includes(`id=${linkedLibrary}`)));

  if (css) {
    await page.setViewportSize({ width: 375, height: 800 });
    await page.getByRole("button", { name: "Show more" }).first().waitFor();
    const wide = await page.evaluate(() => [...document.querySelectorAll("body *")].filter((node) => node.getBoundingClientRect().right > window.innerWidth + 1).slice(0, 12).map((node) => `${node.tagName}.${node.className} ${Math.round(node.getBoundingClientRect().left)}-${Math.round(node.getBoundingClientRect().right)}`));
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), `artist page overflows at 375px: ${wide.join(" | ")}`);
  }

  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
