import assert from "node:assert/strict";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

const playwrightModule = process.env.MINT_E2E_PLAYWRIGHT;
if (!playwrightModule) throw new Error("Set MINT_E2E_PLAYWRIGHT to a Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(playwrightModule)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(web, "src");
const result = await build({
  absWorkingDir: web,
  entryPoints: [join(source, "browser/main.tsx")],
  bundle: true,
  write: false,
  format: "iife",
  platform: "browser",
  target: ["es2022"],
  jsx: "automatic",
  define: {
    "process.env.NODE_ENV": JSON.stringify("production"),
  },
});
const script = result.outputFiles[0].text;
const user = {
  id: "00000000-0000-4000-8000-000000000001",
  name: "Example Admin",
  email: "admin@example.test",
  role: "admin",
  status: "active",
};

const browser = await chromium.launch({
  headless: true,
  ...(process.env.MINT_E2E_CHROMIUM_PATH ? { executablePath: process.env.MINT_E2E_CHROMIUM_PATH } : {}),
});
try {
  for (const viewport of [{ width: 1280, height: 900 }, { width: 390, height: 844 }]) {
    const context = await browser.newContext({ viewport });
    const page = await context.newPage();
    let signedIn = false;
    const counts = [];
    await page.route("**/*", async (route) => {
      const url = new URL(route.request().url());
      const reply = (status, data) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(data) });
      if (url.pathname === "/browser.js") return route.fulfill({ status: 200, contentType: "text/javascript", body: script });
      if (url.pathname === "/api/browser-auth/session") return reply(signedIn ? 200 : 401, signedIn ? { user } : { error: "Sign in again." });
      if (url.pathname === "/api/browser-auth/login") {
        signedIn = true;
        return reply(200, { user });
      }
      if (url.pathname === "/api/admin/accounts") {
        counts.push({ query: url.search, signedIn });
        const pending = { id: "00000000-0000-4000-8000-000000000002", name: "Example Member",
          email: "member@example.test", role: "user", status: "pending", requestNote: null,
          createdAt: "2026-01-01T00:00:00Z", approvedAt: null, approvedBy: null };
        return reply(signedIn ? 200 : 401, signedIn ? { users: [pending], nextCursor: null, pending: 1 } : { error: "Sign in again." });
      }
      if (url.pathname.startsWith("/api/")) return reply(503, { error: "Unavailable." });
      return route.fulfill({ status: 200, contentType: "text/html", body: '<div id="root"></div><script src="/browser.js"></script>' });
    });
    await page.goto("https://mint.test/login");
    await page.getByLabel("Email").fill(user.email);
    await page.getByLabel("Password").fill("correct-password");
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await page.waitForURL("https://mint.test/app");
    await page.getByRole("link", { name: "Admin portal (1 pending)" }).waitFor({ timeout: 5000 });
    await page.getByRole("link", { name: "Settings (1 pending in Admin portal)" }).waitFor();
    assert.ok(counts.some(({ query, signedIn: authenticated }) => query === "?status=pending&limit=1" && authenticated));
    assert.equal(await page.getByText("Pending account requests could not be loaded.", { exact: false }).count(), 0);
    await context.close();
  }
} finally {
  await browser.close();
}
