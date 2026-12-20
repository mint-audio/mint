import assert from "node:assert/strict";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

if (!process.env.MINT_E2E_PLAYWRIGHT) throw new Error("Set MINT_E2E_PLAYWRIGHT to a Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(process.env.MINT_E2E_PLAYWRIGHT)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(web, "src");
const bundle = await build({
  absWorkingDir: web, entryPoints: [join(source, "browser/main.tsx")], bundle: true, write: false,
  format: "iife", platform: "browser", target: ["es2022"], jsx: "automatic",
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  plugins: [{ name: "browser-only", setup(builder) {
    builder.onResolve({ filter: /^(server-only|node:|next\/(headers|server)|@mint\/core\/(db|crypto|env|redis|queues)(\/|$))/ },
      (args) => ({ errors: [{ text: `Server-only import ${args.path} is not allowed in the browser bundle.` }] }));
  } }],
});
const script = bundle.outputFiles[0].text;
const user = { id: "00000000-0000-4000-8000-000000000001", name: "Example Admin",
  email: "admin@example.test", role: "admin", status: "active" };
const trackId = "00000000-0000-4000-8000-000000000002";
const browser = await chromium.launch({ headless: true,
  ...(process.env.MINT_E2E_CHROMIUM_PATH ? { executablePath: process.env.MINT_E2E_CHROMIUM_PATH } : {}) });
try {
  for (const viewport of [{ width: 1280, height: 900 }, { width: 390, height: 844 }]) {
    const context = await browser.newContext({ viewport });
    const page = await context.newPage();
    let first = true;
    let controls = { enabled: true, paused: false, executionMode: "hybrid", concurrency: 1,
      maxDurationSec: 3600, timeoutSec: 300, intervalSec: 30, startHourUtc: 0, endHourUtc: 24 };
    let backfill = null;
    const mutations = [];
    await page.route("**/*", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const reply = (status, data) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(data) });
      if (url.pathname === "/browser.js") return route.fulfill({ status: 200, contentType: "text/javascript", body: script });
      if (url.pathname === "/api/browser-auth/session") return reply(200, { user });
      if (url.pathname === "/api/admin/accounts") return reply(200, { users: [], nextCursor: null, pending: 0 });
      if (url.pathname === "/api/player/analysis" && request.method() === "GET") {
        if (first) { first = false; return reply(503, { error: "Analysis diagnostics unavailable." }); }
        return reply(200, { version: 2, total: 3, covered: 1, v1Covered: 1, v2Covered: 0, statuses: { failed: 1 },
          controls, workers: [], backfill, notes: ["Original media is read-only."],
          recent: [{ trackId, title: "Example track", artist: "Example artist", status: "failed",
            attempts: 2, version: 1, updatedAt: "2026-01-01T00:00:00Z", error: "An analysis error was recorded. Check worker logs." }] });
      }
      if (url.pathname.startsWith("/api/player/analysis") && request.method() === "POST") {
        const body = request.postDataJSON();
        mutations.push({ path: url.pathname, body });
        if (body.action === "settings") { controls = body.controls; return reply(200, { controls }); }
        if (body.action === "process-all") {
          backfill = { mode: "missing", status: "queuing", total: 3, scanned: 0, queued: 0 };
          return reply(202, { backfill });
        }
        if (body.action === "cancel-all") { backfill = { ...backfill, status: "cancelled" }; return reply(200, { cancelled: 1 }); }
        if (body.action === "retry") return reply(200, { queued: 1 });
        return reply(400, { error: "Unsupported action." });
      }
      if (url.pathname.startsWith("/api/")) return reply(503, { error: "Unavailable." });
      return route.fulfill({ status: 200, contentType: "text/html", body: '<div id="root"></div><script src="/browser.js"></script>' });
    });
    await page.goto("https://mint.test/app/manage?tab=analysis");
    await page.getByRole("alert").getByText("Analysis diagnostics unavailable.").waitFor();
    await page.getByRole("button", { name: "Retry loading diagnostics" }).click();
    await page.getByText("1 of 3 playable tracks analyzed", { exact: false }).waitFor();
    await page.getByLabel("Concurrent files").fill("2");
    controls = { ...controls, maxDurationSec: 600 };
    await page.getByRole("button", { name: "Refresh diagnostics" }).click();
    await page.getByText("The server controls changed while you were editing.", { exact: false }).waitFor();
    assert.equal(await page.getByRole("button", { name: "Save resource controls" }).isDisabled(), true);
    await page.getByRole("button", { name: "Use current controls" }).click();
    assert.equal(await page.getByLabel("Longest track (seconds)").inputValue(), "600");
    await page.getByRole("button", { name: "Analyze all missing files" }).click();
    await page.getByText("Library scan started. Queueing and processing are separate.").waitFor();
    await page.getByText("Library scan: queuing", { exact: false }).waitFor();
    await page.getByLabel("Concurrent files").fill("3");
    await page.getByRole("button", { name: "Save resource controls" }).click();
    await page.getByText("Resource controls saved.").waitFor();
    await page.getByRole("button", { name: "Retry analysis for Example track" }).click();
    await page.getByText("1 analysis jobs queued.").waitFor();
    await page.getByRole("button", { name: "Cancel pending and running" }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Cancel analysis" }).click();
    await page.getByText("1 analysis jobs cancelled.").waitFor();
    assert.deepEqual(mutations.map(({ path, body }) => [path, body.action]), [
      ["/api/player/analysis", "process-all"], ["/api/player/analysis", "settings"],
      [`/api/player/analysis/${trackId}`, "retry"], ["/api/player/analysis", "cancel-all"],
    ]);
    assert.equal(mutations[1].body.controls.concurrency, 3);
    await context.close();
  }
  const context = await browser.newContext();
  const page = await context.newPage();
  let analysisRequests = 0;
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === "/browser.js") return route.fulfill({ status: 200, contentType: "text/javascript", body: script });
    if (url.pathname === "/api/browser-auth/session") return route.fulfill({ status: 200, json: { user: { ...user, role: "user" } } });
    if (url.pathname.startsWith("/api/")) {
      if (url.pathname.startsWith("/api/player/analysis")) analysisRequests++;
      return route.fulfill({ status: 403, json: { error: "Administrator access required" } });
    }
    return route.fulfill({ status: 200, contentType: "text/html", body: '<div id="root"></div><script src="/browser.js"></script>' });
  });
  await page.goto("https://mint.test/app/manage?tab=analysis");
  await page.getByText("An administrator account is required for this page.").waitFor();
  assert.equal(analysisRequests, 0);
  await context.close();
} finally {
  await browser.close();
}
