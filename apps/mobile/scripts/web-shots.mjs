// Drive the web preview (npm run web) at phone size and save screenshots.
//
//   npm run web:shots -- shot:home "tap:Blue Hour" shot:album "tap:Second Light" wait:800 shot:mini
//   npm run web:shots -- --web /app/library shot:web-library      # web app (Rust fixture only)
//
// Steps: shot:<name> · tap:<accessible label or text> · wait:<ms> · go:<path> · scroll:<px> · dump · url
// Screenshots land in .expo/visual/web/ (ignored). Use fictional fixture data only.
import { chromium } from "playwright-core";
import { existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const args = process.argv.slice(2);
const webMode = args[0] === "--web";
if (webMode) args.shift();
const origin = process.env.MINT_PREVIEW_URL ?? (webMode ? "http://127.0.0.1:8098" : "http://127.0.0.1:8097");
// Fixture login by default. For your own server, pass MINT_PREVIEW_EMAIL and MINT_PREVIEW_PASSWORD_FILE
// (a file only you can read) so the password never appears in shell history or logs.
const email = process.env.MINT_PREVIEW_EMAIL ?? "demo@example.test";
const password = process.env.MINT_PREVIEW_PASSWORD_FILE ? readFileSync(process.env.MINT_PREVIEW_PASSWORD_FILE, "utf8").trim() : "demo";
const out = resolve(".expo/visual/web");
mkdirSync(out, { recursive: true, mode: 0o700 });

function browserPath() {
  if (process.env.MINT_CHROMIUM) return process.env.MINT_CHROMIUM;
  const cache = join(homedir(), ".cache", "ms-playwright");
  const shell = existsSync(cache) && readdirSync(cache).filter(name => /^chromium_headless_shell-\d+$/.test(name)).sort().at(-1);
  return shell ? join(cache, shell, "chrome-headless-shell-linux64", "chrome-headless-shell") : undefined;
}
// Without root, NSS can be unpacked with `apt-get download libnspr4 libnss3` + `dpkg-deb -x` into MINT_CHROMIUM_LIBS.
const libs = process.env.MINT_CHROMIUM_LIBS ?? join(homedir(), ".local/chromium-libs/usr/lib/x86_64-linux-gnu");
const browser = await chromium.launch({
  executablePath: browserPath(), args: ["--autoplay-policy=no-user-gesture-required"],
  env: { ...process.env, ...(existsSync(libs) ? { LD_LIBRARY_PATH: [libs, process.env.LD_LIBRARY_PATH].filter(Boolean).join(":") } : {}) },
});
const context = await browser.newContext({
  viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true,
  storageState: existsSync(join(out, `.state-${webMode ? "web" : "app"}-${new URL(origin).host.replace(/[^a-z0-9.-]/gi, "_")}.json`)) ? join(out, `.state-${webMode ? "web" : "app"}-${new URL(origin).host.replace(/[^a-z0-9.-]/gi, "_")}.json`) : undefined,
});
const page = await context.newPage();
const logs = [];
page.on("console", message => { if (["error", "warning"].includes(message.type())) logs.push(`${message.type()}: ${message.text()}`); });
page.on("response", response => { if (response.status() >= 400) logs.push(`http ${response.status()}: ${response.request().method()} ${response.url().replace(/[?#].*/, "")}`); });
page.on("pageerror", error => logs.push(`pageerror: ${error.message}`));

const first = args[0]?.startsWith("go:") ? args.shift().slice(3) : webMode ? "/app" : "/";
await page.goto(origin + first, { waitUntil: "load" });
await page.waitForTimeout(1500);

if (!webMode && await page.getByLabel("Mint server").count()) {
  await page.getByLabel("Mint server").fill(process.env.MINT_PREVIEW_SERVER ?? origin);
  await page.getByLabel("Email").fill(email);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await page.waitForTimeout(1500);
}
if (webMode && await page.locator('input[type="password"]').count()) {
  await page.locator('input[type="email"], input[name="email"]').first().fill(email);
  await page.locator('input[type="password"]').fill(password);
  await page.locator('button[type="submit"]').first().click();
  await page.waitForTimeout(2000);
}
await context.storageState({ path: join(out, `.state-${webMode ? "web" : "app"}-${new URL(origin).host.replace(/[^a-z0-9.-]/gi, "_")}.json`) });

for (const step of args) {
  const [kind, ...rest] = step.split(":");
  const value = rest.join(":");
  if (kind === "shot") {
    const file = join(out, `${value}.png`);
    await page.screenshot({ path: file });
    console.log(file);
  } else if (kind === "tap") {
    // Inactive tabs and covered stack screens stay mounted on web: tap the match that is on top.
    const candidates = [page.getByLabel(value, { exact: true }), page.getByText(value, { exact: true })];
    let target;
    for (const locator of candidates) {
      for (const match of await locator.filter({ visible: true }).all()) {
        const onTop = await match.evaluate(el => {
          const box = el.getBoundingClientRect();
          const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
          return !!hit && (el.contains(hit) || hit.contains(el));
        });
        if (onTop) { target = match; break; }
      }
      if (target) break;
    }
    if (!target) throw new Error(`Nothing on top labelled ${value}`);
    await target.click({ timeout: 5000 });
    await page.waitForTimeout(700);
  } else if (kind === "type") { await page.keyboard.type(value); await page.keyboard.press("Enter"); await page.waitForTimeout(800); }
  else if (kind === "wait") await page.waitForTimeout(Number(value));
  else if (kind === "go") { await page.goto(origin + value, { waitUntil: "load" }); await page.waitForTimeout(1500); }
  else if (kind === "scroll") { await page.mouse.move(195, 420); await page.mouse.wheel(0, Number(value)); await page.waitForTimeout(400); }
  else if (kind === "dump") {
    // List visible controls by accessible name, to find tap targets.
    console.log(await page.evaluate(() => [...document.querySelectorAll("button,a,[role=button],[role=link],[role=tab],input")]
      .filter(el => el.checkVisibility() && el.getBoundingClientRect().height > 0)
      .map(el => `${el.getAttribute("role") ?? el.tagName.toLowerCase()}: ${el.getAttribute("aria-label") ?? el.textContent?.trim().slice(0, 40)}`)
      .join("\n")));
  } else if (kind === "url") console.log(page.url());
  // hold:x,y,dy[,dx] presses and moves without letting go; release: lets go. Shows a gesture mid-drag.
  else if (kind === "hold") {
    const [x, y, dy, dx = 0] = value.split(",").map(Number);
    await page.mouse.move(x, y); await page.mouse.down();
    for (let i = 1; i <= 12; i++) { await page.mouse.move(x + dx * i / 12, y + dy * i / 12); await page.waitForTimeout(16); }
    await page.waitForTimeout(150);
  }
  else if (kind === "release") { await page.mouse.up(); await page.waitForTimeout(900); }
  else if (kind === "drag") {
    const [x, y, dy] = value.split(",").map(Number);
    await page.mouse.move(x, y); await page.mouse.down();
    for (let i = 1; i <= 12; i++) await page.mouse.move(x, y + dy * i / 12);
    await page.mouse.up(); await page.waitForTimeout(700);
  }
  else if (kind === "js") console.log(JSON.stringify(await page.evaluate(value)));
  else throw new Error(`Unknown step ${step}`);
}
if (logs.length) console.log(`\nConsole:\n${[...new Set(logs)].slice(0, 20).join("\n")}`);
await browser.close();
