// Live multi-device seek check. Run against a signed-in-capable Mint instance:
//   MINT_E2E_PLAYWRIGHT=/path/to/playwright/index.mjs MINT_E2E_URL=https://… MINT_E2E_EMAIL=… MINT_E2E_PASSWORD=… \
//   MINT_E2E_CHROMIUM=/path/to/chrome node tests/multi-device-seek.e2e.mjs
// Three browsers share one account: A plays, B and C watch. B's wall clock is 6s ahead and C's 4s behind, which is
// how a phone and a laptop actually disagree. Every scenario is judged on sampled slider positions, not on logs.
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const modulePath = process.env.MINT_E2E_PLAYWRIGHT;
const base = process.env.MINT_E2E_URL, email = process.env.MINT_E2E_EMAIL, password = process.env.MINT_E2E_PASSWORD;
if (!modulePath || !base || !email || !password) throw new Error("Set MINT_E2E_PLAYWRIGHT, MINT_E2E_URL, MINT_E2E_EMAIL and MINT_E2E_PASSWORD.");
const { chromium } = await import(pathToFileURL(resolve(modulePath)).href);
const browser = await chromium.launch({ executablePath: process.env.MINT_E2E_CHROMIUM, args: ["--autoplay-policy=no-user-gesture-required"] });

// One sign-in is shared so repeated runs stay under the login rate limit; each context is still its own device.
const session = await (async () => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await page.goto(`${base}/login`);
  await page.fill("input[type=email],input[name=email]", email);
  await page.fill("input[type=password]", password);
  await page.keyboard.press("Enter");
  await page.waitForURL(/\/app/, { timeout: 30_000 });
  // Devices left online by an earlier run would be mirrored instead of A, so wait for the account to go quiet.
  for (let attempt = 0; attempt < 40; attempt++) {
    const devices = await page.evaluate(() => fetch("/api/devices").then((response) => response.json()));
    if (!devices.some((device) => device.online)) break;
    await page.waitForTimeout(2000);
  }
  const state = await context.storageState();
  await context.close();
  return state;
})();

async function open(name, skewMs) {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1280, height: 800 }, storageState: session });
  await context.addInitScript(({ skew, label }) => {
    const real = Date.now.bind(Date);
    window.__real = real;
    Date.now = () => real() + skew;
    window.__samples = [];
    setInterval(() => {
      const seek = document.querySelector('input[aria-label="Seek"]');
      if (seek) window.__samples.push([real(), Number(seek.value) / 1000]);
    }, 50);
    window.__label = label;
  }, { skew: skewMs, label: name });
  const page = await context.newPage();
  return page;
}

const pages = { A: await open("A", 0), B: await open("B", 6000), C: await open("C", -4000) };
await pages.A.goto(`${base}/app/library`);
await pages.B.goto(`${base}/app/library`);
await pages.C.goto(`${base}/app/library`);
await pages.A.getByRole("button", { name: /^play all$/i }).first().click();
await pages.A.waitForFunction(() => window.__samples.at(-1)?.[1] > 1, null, { timeout: 30_000 });
await Promise.all([pages.B, pages.C].map((page) => page.waitForFunction(() => window.__samples.at(-1)?.[1] > 1, null, { timeout: 30_000 })));

async function drag(page, from, to, steps = 12) {
  const box = await page.locator('input[aria-label="Seek"]').first().boundingBox();
  const x = (fraction) => box.x + 8 + (box.width - 16) * fraction, y = box.y + box.height / 2;
  await page.mouse.move(x(from), y);
  await page.mouse.down();
  for (let step = 1; step <= steps; step++) { await page.mouse.move(x(from + (to - from) * step / steps), y); await page.waitForTimeout(60); }
  await page.mouse.up();
  return Date.now();
}

const samplesOf = async () => Object.fromEntries(await Promise.all(Object.entries(pages).map(async ([name, page]) => [name, await page.evaluate(() => window.__samples)])));
const at = (series, t) => series.reduce((best, sample) => Math.abs(sample[0] - t) < Math.abs(best[0] - t) ? sample : best)[1];

const failures = [];
async function scenario(name, dragger, from, to) {
  const marker = Date.now();
  const released = await drag(pages[dragger], from, to);
  await pages.A.waitForTimeout(7000);
  const data = await samplesOf();
  const end = Date.now();
  // The seek must really have happened, not just agreed on a wrong place.
  const duration = Number(await pages.A.locator('input[aria-label="Seek"]').first().getAttribute("max")) / 1000;
  const wanted = to * duration + 3;
  if (Math.abs(at(data.A, released + 3000) - wanted) > 4) failures.push(`${name}: A is at ${at(data.A, released + 3000).toFixed(1)}s, expected about ${wanted.toFixed(1)}s`);
  for (const [viewer, series] of Object.entries(data)) {
    // Loop and snap-back detector: after release no device may jump more than 1.5s between consecutive samples
    // (the one jump to the target happens within 2s of release) and none may bounce back toward the old position.
    const after = series.filter(([t]) => t > released + 2000 && t < end);
    for (let i = 1; i < after.length; i++) {
      if (Math.abs(after[i][1] - after[i - 1][1]) > 1.5) failures.push(`${name}: ${viewer} jumped ${after[i - 1][1]} -> ${after[i][1]} at +${after[i][0] - released}ms`);
    }
    for (const t of [released + 2500, released + 4000, released + 6000]) {
      const gap = Math.abs(at(series, t) - at(data.A, t));
      if (gap > 1.5) failures.push(`${name}: ${viewer} is ${gap.toFixed(1)}s from A at +${t - released}ms`);
    }
  }
  console.log(`${name}: ok after ${end - marker}ms`);
}

await scenario("remote scrub (B drags)", "B", 0.2, 0.7);
await scenario("remote scrub (C drags)", "C", 0.1, 0.5);
await scenario("self scrub (A drags)", "A", 0.3, 0.8);
for (let i = 0; i < 3; i++) await scenario(`rapid remote scrub ${i + 1}`, "B", 0.15 + i * 0.1, 0.6 - i * 0.1);
await scenario("rapid self scrub", "A", 0.7, 0.2);

await browser.close();
assert.deepEqual(failures, [], failures.join("\n"));
console.log("multi-device seek: every device stayed within 1.5s of the playback device");
