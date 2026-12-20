import assert from "node:assert/strict";
import { build } from "esbuild";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const playwrightModule = process.env.MINT_E2E_PLAYWRIGHT;
if (!playwrightModule) throw new Error("Set MINT_E2E_PLAYWRIGHT to a Playwright index.mjs.");
const { webkit } = await import(pathToFileURL(resolve(playwrightModule)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const bundle = await build({
  entryPoints: [resolve(web, "src/browser/auth-api.ts")],
  bundle: true, write: false, format: "iife", globalName: "MintAuth", platform: "browser",
});
const origin = "https://mint-qa.vancecraft.com";
const user = {
  id: "00000000-0000-4000-8000-000000000001",
  name: "Fixture Listener", email: "listener@example.test", role: "user", status: "active",
};
const browser = await webkit.launch();
try {
  const page = await browser.newPage();
  const mutations = [];
  await page.route(`${origin}/**`, async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === "/login") {
      return route.fulfill({
        contentType: "text/html",
        body: '<!doctype html><meta name="referrer" content="no-referrer"><title>Origin fixture</title>',
      });
    }
    const headers = await request.allHeaders();
    const reply = (status, body, extra = {}) => route.fulfill({
      status, contentType: "application/json", body: JSON.stringify(body),
      headers: { "cache-control": "no-store", ...extra },
    });
    if (request.method() !== "GET") {
      mutations.push({ path, origin: headers.origin, referer: headers.referer });
      if (headers.origin !== origin) return reply(403, { error: "Origin not allowed." });
    }
    if (path === "/api/browser-auth/login") {
      assert.deepEqual(request.postDataJSON(), { email: user.email, password: "fixture-password" });
      return reply(200, { user }, {
        "set-cookie": "mint_fixture=approved; Path=/; HttpOnly; Secure; SameSite=Lax",
      });
    }
    if (path === "/api/browser-auth/session") {
      // WebKit interception runs before it attaches cookies to the request.
      const cookies = await page.context().cookies(request.url());
      return cookies.some((cookie) => cookie.name === "mint_fixture" && cookie.value === "approved")
        ? reply(200, { user }) : reply(401, { error: "Sign in again." });
    }
    if (path === "/api/browser-auth/logout") {
      return reply(200, { ok: true }, {
        "set-cookie": "mint_fixture=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0",
      });
    }
    if (path === "/api/browser-auth/request-access") return reply(200, { ok: true });
    throw new Error(`Unexpected fixture request: ${path}`);
  });
  await page.goto(`${origin}/login`);
  await page.addScriptTag({ content: bundle.outputFiles[0].text });
  const before = await page.evaluate(async () => {
    const response = await fetch("/api/browser-auth/login", {
      method: "POST", mode: "same-origin", credentials: "same-origin",
      headers: { "content-type": "application/json" }, body: "{}",
    });
    return { status: response.status, body: await response.json() };
  });
  assert.deepEqual(before, { status: 403, body: { error: "Origin not allowed." } });
  assert.equal(mutations[0].origin, "null");
  const signedIn = await page.evaluate(async ({ email, password }) =>
    MintAuth.browserLogin(email, password), { email: user.email, password: "fixture-password" });
  assert.deepEqual(signedIn, user);
  const cookie = (await page.context().cookies(origin)).find((cookie) => cookie.name === "mint_fixture");
  assert.equal(cookie?.httpOnly, true);
  assert.equal(cookie?.secure, true);
  assert.equal(await page.evaluate(() => document.cookie), "");
  await page.evaluate(() => MintAuth.browserLogout());
  assert.equal(await page.evaluate(() => MintAuth.browserSession()), null);
  assert.deepEqual(await page.evaluate((email) => MintAuth.browserRequestAccess({
    name: "Fixture Listener", email, password: "fixture-password",
    confirm: "fixture-password", note: "", website: "",
  }), user.email), { ok: true });
  for (const mutation of mutations.slice(1)) {
    assert.equal(mutation.origin, origin);
    assert.equal(mutation.referer, undefined);
  }
  console.log("WebKit: reproduced old Origin rejection; fixed login, cookie session, logout and access request pass with no referrer.");
} finally {
  await browser.close();
}
