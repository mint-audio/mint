import assert from "node:assert/strict";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

const modulePath = process.env.MINT_E2E_PLAYWRIGHT;
if (!modulePath) throw new Error("Set MINT_E2E_PLAYWRIGHT to the Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(modulePath)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(web, "src");
const bundle = await build({
  absWorkingDir: web, bundle: true, write: false, format: "esm", platform: "browser", jsx: "automatic",
  stdin: { contents: `import React from "react"; import { createRoot } from "react-dom/client";
    import { BrowserListeningHistory } from "./history"; createRoot(document.getElementById("root")).render(<BrowserListeningHistory />);`,
  resolveDir: join(source, "browser"), loader: "jsx" },
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  plugins: [{
    name: "test-player",
    setup(builder) {
      builder.onResolve({ filter: /^\.\/player$/ }, (args) => (
        /music-(track-list|item)\.tsx$/.test(args.importer) ? { path: "player", namespace: "test" } : null
      ));
      builder.onLoad({ filter: /.*/, namespace: "test" }, () => ({
        contents: `export const usePlayer = () => ({ready:true,command:(command) => window.playCommands.push(command)});
          export const TrackMenuButton = ({item,options}) => options.extraActions.map((action) =>
            <button key={action.label} onClick={action.onSelect}>{action.label + ": " + item.title}</button>);`, loader: "jsx", resolveDir: source,
      }));
    },
  }],
});

const trackId = "00000000-0000-4000-8000-000000000002";
const row = (n, trackId = `00000000-0000-4000-8000-${String(n + 1).padStart(12, "0")}`) => ({
  event: { id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`, trackId,
    createdAt: "2026-01-01T00:00:00Z", listenedMs: 2000, completed: false },
  track: { id: trackId, title: `Test song ${n}`, artist: "Test artist", album: null, year: null,
    durationSec: 90, stage: "ready", progress: 1, detail: null, source: null, artworkUrl: "",
    youtubeVideoId: null, updatedAt: "2026-01-01T00:00:00Z" },
});
let rows = Array.from({ length: 101 }, (_, index) => row(index + 1));
let privateSession = false, fail = true, listenBrainz = null;
const calls = [];
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.addInitScript(() => {
    window.playCommands = [];
    window.resets = 0;
    window.addEventListener("mint:private-session", () => { window.resets++; });
  });
  await page.route("**/*", async (route) => {
    const request = route.request(), url = new URL(request.url()), method = request.method();
    const json = (body, status = 200) => route.fulfill({ json: body, status });
    if (url.pathname === "/") return route.fulfill({ contentType: "text/html", body: '<div id="root"></div><script type="module" src="/test.js"></script>' });
    if (url.pathname === "/test.js") return route.fulfill({ contentType: "text/javascript", body: bundle.outputFiles[0].text });
    calls.push({ path: url.pathname, query: url.search, method });
    if (url.pathname === "/api/music/preferences") {
      if (method === "PATCH") privateSession = request.postDataJSON().privateSession;
      return json({ privateSession, likes: [], exclusions: [] });
    }
    if (url.pathname === "/api/music/history" && method === "GET") {
      if (fail) return json({ error: "Try again." }, 503);
      const start = Number(url.searchParams.get("page")) * 100;
      return json({ entries: rows.slice(start, start + 101) });
    }
    if (url.pathname === "/api/music/history" && method === "DELETE") { rows = []; return json({ ok: true }); }
    if (url.pathname.startsWith("/api/music/history/") && method === "DELETE") {
      rows = rows.filter((entry) => !url.pathname.endsWith(entry.event.id));
      return json({ ok: true });
    }
    if (url.pathname === "/api/music/listenbrainz") {
      if (method === "PUT" && request.postDataJSON().token !== "example") return json({ error: "ListenBrainz doesn’t know that token. Copy it again." }, 400);
      if (method !== "GET") listenBrainz = method === "PUT" ? "ada" : null;
      return json({ username: listenBrainz, refused: false });
    }
    return json({ error: "Unexpected request." }, 404);
  });
  await page.goto("http://mint.test/");
  await page.getByRole("alert").getByText("Try again.").waitFor();
  fail = false;
  await page.getByRole("button", { name: "Retry loading history" }).click();
  await page.getByRole("button", { name: "Play Test song 1", exact: true }).click();
  assert.equal((await page.evaluate(() => window.playCommands))[0].item.id, trackId);
  await page.getByRole("button", { name: "Start private session" }).click();
  await page.getByText("Private session is on for your account.", { exact: false }).waitFor();
  assert.equal(privateSession, true);
  assert.equal(await page.evaluate(() => window.resets), 2);
  await page.getByRole("button", { name: "Next", exact: true }).click();
  await page.getByText("Page 2", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Remove from history: Test song 101" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  assert.equal(rows.length, 101);
  await page.getByRole("button", { name: "Remove from history: Test song 101" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Remove", exact: true }).click();
  await page.getByText("Removed from your history.", { exact: true }).waitFor();
  assert.equal(rows.length, 100);
  await page.getByRole("button", { name: "Delete all history", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete all history", exact: true }).click();
  await page.getByRole("heading", { name: "A fresh start." }).waitFor();
  assert.equal(rows.length, 0);
  assert.equal(await page.evaluate(() => window.resets), 6);
  assert.ok(calls.some((call) => call.query === "?page=1"));
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByLabel("User token").fill("old");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByText("doesn’t know that token", { exact: false }).waitFor();
  await page.getByLabel("User token").fill("example");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("link", { name: "ada", exact: true }).waitFor();
  assert.equal(await page.getByLabel("User token").count(), 0);
  await page.getByRole("button", { name: "Disconnect", exact: true }).click();
  await page.getByText("Also save new plays to your ListenBrainz profile.", { exact: false }).waitFor();
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
