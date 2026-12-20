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
const user = { id: "00000000-0000-4000-8000-000000000001", name: "Admin",
  email: "admin@example.test", role: "admin", status: "active" };
const id = "00000000-0000-4000-8000-000000000002";
const updatedAt = "2026-01-01T00:00:00.123456Z";
const browser = await chromium.launch({ headless: true,
  ...(process.env.MINT_E2E_CHROMIUM_PATH ? { executablePath: process.env.MINT_E2E_CHROMIUM_PATH } : {}) });
try {
  for (const viewport of [{ width: 1280, height: 900 }, { width: 390, height: 844 }]) {
    const context = await browser.newContext({ viewport });
    const page = await context.newPage();
    let first = true;
    let state = "failed";
    const requests = [];
    await page.route("**/*", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const reply = (status, data) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(data) });
      if (url.pathname === "/browser.js") return route.fulfill({ status: 200, contentType: "text/javascript", body: script });
      if (url.pathname === "/api/browser-auth/session") return reply(200, { user });
      if (url.pathname === "/api/admin/accounts") return reply(200, { users: [], nextCursor: null, pending: 0 });
      if (url.pathname === "/api/admin/acquisition-jobs") {
        requests.push({ path: url.pathname, filter: url.searchParams.get("state") });
        if (first) { first = false; return reply(503, { error: "Jobs unavailable." }); }
        return reply(200, { jobs: url.searchParams.get("state") === "running" ? [] : [{
          trackId: id, title: "Example track", artist: "Example artist", state, attempts: 2, updatedAt,
          retryAllowed: state === "failed",
        }], nextCursor: null });
      }
      if (url.pathname === `/api/admin/acquisition-jobs/${id}/retry`) {
        requests.push({ path: url.pathname, body: request.postDataJSON() });
        state = "queued";
        return reply(200, { queued: true });
      }
      if (url.pathname.startsWith("/api/")) return reply(503, { error: "Unavailable." });
      return route.fulfill({ status: 200, contentType: "text/html", body: '<div id="root"></div><script src="/browser.js"></script>' });
    });
    await page.goto("https://mint.test/app/manage?tab=jobs");
    await page.getByRole("alert").getByText("Jobs unavailable.").waitFor();
    await page.getByRole("button", { name: "Retry loading jobs" }).click();
    await page.getByRole("button", { name: "Retry acquisition for Example track" }).click();
    await page.getByText("Acquisition queued for retry.").waitFor();
    await page.getByText("Example artist · queued", { exact: false }).waitFor();
    await page.getByLabel("Job status").selectOption("running");
    await page.getByText("No acquisition jobs in this view.").waitFor();
    assert.deepEqual(requests.find((entry) => entry.body)?.body, { updatedAt });
    assert.equal(requests.at(-1)?.filter, "running");
    await context.close();
  }
  const context = await browser.newContext();
  const page = await context.newPage();
  let jobRequests = 0;
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === "/browser.js") return route.fulfill({ status: 200, contentType: "text/javascript", body: script });
    if (url.pathname === "/api/browser-auth/session") return route.fulfill({ status: 200, json: { user: { ...user, role: "user" } } });
    if (url.pathname.startsWith("/api/")) {
      if (url.pathname.startsWith("/api/admin/acquisition-jobs")) jobRequests++;
      return route.fulfill({ status: 403, json: { error: "Administrator access required" } });
    }
    return route.fulfill({ status: 200, contentType: "text/html", body: '<div id="root"></div><script src="/browser.js"></script>' });
  });
  await page.goto("https://mint.test/app/manage?tab=jobs");
  await page.getByText("An administrator account is required for this page.").waitFor();
  assert.equal(jobRequests, 0);
  await context.close();
} finally {
  await browser.close();
}
