// Takes the pictures from the filled scratch server: the browser app from the server itself, the phone app and the
// Windows app from their page, behind a small server of its own that passes /api and /ws on. Waits for covers, type
// and music, and fails on an error in the page, a missing cover, the wrong typeface or a name that mustn't be seen.
import { createServer, request } from "node:http";
import { existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs";
import { connect } from "node:net";
import { homedir } from "node:os";
import { createRequire } from "node:module";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import sharp from "sharp";

const repo = join(dirname(fileURLToPath(import.meta.url)), "../..");
// The phone app's own scripts use the same one.
const { chromium } = createRequire(join(repo, "apps/mobile/package.json"))("playwright-core");
const { MINT_SHOTS_ORIGIN: origin, MINT_SHOTS_STATE: statePath, MINT_SHOTS_PAGE: appPage, MINT_SHOTS_TYPE: typeFolder } = process.env;
if (!origin || !statePath || !appPage || !typeFolder) throw new Error("Run this through scripts/screenshots/run.sh.");
const state = JSON.parse(readFileSync(statePath, "utf8"));
const music = JSON.parse(readFileSync(new URL("music.json", import.meta.url), "utf8"));
const only = new Set((process.env.MINT_SHOTS_ONLY ?? "").split(",").filter(Boolean));
const docs = join(repo, "docs/screenshots"), landing = join(repo, "apps/web/public/landing");
for (const folder of [docs, landing]) mkdirSync(folder, { recursive: true });

// ----- what to take -----------------------------------------------------------------------------------------------

const desk = { width: 1440, height: 900 }, phone = { width: 390, height: 844, scale: 2 };
const pictures = [
  { name: "web-home", in: "web", ...desk, take: async (page) => { await listen(page); await go(page, "/app"); }, landing: { width: 1440 } },
  // A little more room, so that the names under the artists show.
  { name: "web-search", in: "web", width: 1536, height: 960, out: { width: 1440 }, take: async (page) => {
    await listen(page);
    await page.route("**/api/plugins/search?*", creditedOnly);
    await go(page, "/app/search");
    const found = page.waitForResponse((answer) => answer.url().includes("/api/plugins/search?") && answer.url().includes(`q=${music.search}`));
    await page.getByRole("searchbox").first().fill(music.search);
    await found;
    await page.getByRole("heading", { name: "Artists", exact: true }).waitFor();
  }, landing: { width: 1440 } },
  { name: "web-album", in: "web", ...desk, take: async (page) => { await listen(page); await go(page, `/app/album/${state.albums[music.album]}`); await page.getByText(/CC BY/).first().waitFor(); } },
  { name: "web-jam", in: "web", as: "sam", ...desk, take: async (page) => {
    await page.goto(`${origin}/app`);
    await page.getByRole("button", { name: "Play", exact: true }).first().click();
    await playFrom(page, 0);
    await page.getByRole("button", { name: /^Open Jam/ }).first().click();
    await page.getByText("3 listening").waitFor();
  } },
  { name: "web-plugins", in: "web", ...desk, take: async (page) => { await listen(page); await go(page, "/app/manage?tab=plugins"); await page.getByText("Free music", { exact: true }).first().waitFor(); } },
  ...["hifi", "arcade", "press"].map((theme) => ({ name: `web-theme-${theme}`, in: "web", theme, ...(theme === "hifi" ? desk : { width: 1200, height: 750 }), out: { width: 960 }, take: async (page) => { await listen(page); await go(page, "/app"); } })),
  { name: "app-home", in: "phone", ...phone, take: async (page) => { await listenInApp(page); await tap(page, "Home"); } },
  { name: "app-now-playing", in: "phone", ...phone, take: async (page) => { await listenInApp(page); await tap(page, "Expand player"); }, landing: { width: 780 } },
  { name: "app-library", in: "phone", ...phone, take: async (page) => { await listenInApp(page); await tap(page, "Your Library"); } },
  { name: "app-lyrics", in: "phone", ...phone, take: async (page) => { await listenInApp(page, 7.4); await tap(page, "Expand player"); await tap(page, "Lyrics"); await page.getByText(lines[1]).first().waitFor(); } },
  { name: "desktop-home", in: "windows", width: 1360, height: 850, take: async (page) => { await listenInApp(page); await tap(page, "Home"); } },
  { name: "landing", in: "front", width: 1440, height: 900, full: true, take: async (page) => { await page.goto(origin); await scrollThrough(page); } },
  { name: "landing-phone", in: "front", ...phone, full: true, take: async (page) => { await page.goto(origin); await scrollThrough(page); } },
].filter(({ name }) => !only.size || only.has(name));
if (!pictures.length) throw new Error("No picture has that name.");

/** Nobody in the pictures sees these. */
const never = /youtube|grand theft|torbox|admin@/i;
/** Made-up words, the same as in apps/mobile/scripts/visual-server.mjs: a free recording doesn't free its words. */
const lines = ["Paper lanterns over the bay", "We hum along, the tide hums back", "Hold the note till morning light", "Let it go and sing again"];
const at = (seconds) => `0${Math.floor(seconds / 60)}:${(seconds % 60).toFixed(2).padStart(5, "0")}`;
const lyrics = { offsetMs: 0, source: "Mint", lyrics: { instrumental: false, plainLyrics: null, syncedLyrics: Array.from({ length: 48 }, (_, i) =>
  `[${at(i * 4)}]${lines[i % 4].split(" ").map((word, j) => `<${at(i * 4 + j / 2)}>${word} `).join("")}`).join("\n") } };

// ----- the app's page, with the server behind it ------------------------------------------------------------------

const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".json": "application/json", ".png": "image/png", ".svg": "image/svg+xml", ".ttf": "font/ttf", ".woff2": "font/woff2", ".ico": "image/x-icon" };
const server = new URL(origin);
// Pictures and sound in the page can't carry the sign-in, so they get the one the page used last.
let bearer = "";
const dress = (headers, pathname) => {
  const dressed = { ...headers, host: server.host, origin: server.origin };
  delete dressed.referer; delete dressed.cookie;
  if (dressed.authorization) bearer = dressed.authorization; else if (bearer && !pathname.startsWith("/api/app-auth/")) dressed.authorization = bearer;
  return dressed;
};
const appServer = createServer((req, res) => {
  const { pathname } = new URL(req.url, "http://app");
  if (pathname.startsWith("/api/")) {
    const onward = request({ host: server.hostname, port: server.port, path: req.url, method: req.method, headers: dress(req.headers, pathname) },
      (answer) => { res.writeHead(answer.statusCode, answer.headers); answer.pipe(res); });
    onward.on("error", () => res.writeHead(502).end());
    req.pipe(onward);
    return;
  }
  const font = /^\/fonts\/([\w-]+\.woff2)$/.exec(pathname)?.[1];
  const file = font ? [join(repo, "node_modules/@fontsource-variable/figtree/files", font), join(typeFolder, font)].find(existsSync) : join(appPage, normalize(pathname === "/" ? "/index.html" : decodeURIComponent(pathname)));
  if (!file || !existsSync(file)) return void res.writeHead(404).end();
  res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream" }).end(readFileSync(file));
}).on("upgrade", (req, socket, head) => {
  const onward = connect(Number(server.port), server.hostname, () => {
    onward.write(`${req.method} ${req.url} HTTP/1.1\r\n${Object.entries({ ...req.headers, host: server.host, origin: server.origin }).filter(([name]) => name !== "cookie").map(([name, value]) => `${name}: ${value}`).join("\r\n")}\r\n\r\n`);
    onward.write(head);
    socket.pipe(onward).pipe(socket);
  });
  onward.on("error", () => socket.destroy());
  socket.on("error", () => onward.destroy());
});
await new Promise((ready) => appServer.listen(0, "127.0.0.1", ready));
const appOrigin = `http://127.0.0.1:${appServer.address().port}`;

// ----- things people do -------------------------------------------------------------------------------------------

/** Opens another page the way a link does, so the music goes on. */
const go = (page, path) => page.evaluate((path) => { history.pushState(null, "", path); dispatchEvent(new PopStateEvent("popstate")); }, path);
/** Free music finds far more than may be shown here, so the search leaves out what isn't in credits.json. */
async function creditedOnly(route) {
  const response = await route.fetch(), answer = await response.json();
  const fine = (item) => [...JSON.stringify(item).matchAll(/\/picture\?url=([^&"]+)/g)].every(([, url]) => state.covers.includes(decodeURIComponent(url)));
  for (const list of [answer, ...answer.shelves ?? []]) for (const key of ["items", "results"]) if (list[key]) list[key] = list[key].filter(fine);
  if (answer.shelves) answer.shelves = answer.shelves.filter(({ items }) => items.length);
  await route.fulfill({ response, json: answer });
}
/** Moves the song that plays to `seconds` and waits until it goes on from there. */
async function playFrom(page, seconds) {
  await page.waitForFunction(() => [...heard].some((sound) => !sound.paused && sound.currentTime > 0.1), undefined, { timeout: 60_000 });
  await page.evaluate((seconds) => { for (const sound of heard) if (!sound.paused) sound.currentTime = seconds; }, seconds);
  await page.waitForFunction((seconds) => [...heard].some((sound) => !sound.paused && sound.currentTime > seconds), seconds, { timeout: 60_000 });
}
async function listen(page) {
  await page.goto(`${origin}/app/collection/${state.playlist}`);
  await page.getByRole("button", { name: `Play ${music.playing}`, exact: true }).first().click();
  await playFrom(page, 74);
  // The click scrolled down to the song, and the next page would start there.
  await page.evaluate(() => { for (const node of document.querySelectorAll("*")) if (node.scrollTop) node.scrollTop = 0; });
}
/** Taps what is on top: covered pages stay in the app's page. */
async function tap(page, name) {
  for (const end = Date.now() + 30_000; Date.now() < end; await page.waitForTimeout(200)) {
    for (const found of await page.getByLabel(name, { exact: true }).or(page.getByText(name, { exact: true })).filter({ visible: true }).all()) {
      const top = await found.evaluate((node) => { const box = node.getBoundingClientRect(), hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2); return !!hit && (node.contains(hit) || hit.contains(node)); }).catch(() => false);
      if (top) return found.click();
    }
  }
  throw new Error(`Nothing to tap named ${name}`);
}
async function listenInApp(page, seconds = 74) {
  await page.goto(appOrigin);
  await tap(page, "Your Library");
  await tap(page, "Evening walk");
  await page.getByText(music.playing, { exact: true }).first().waitFor();
  await page.mouse.move(page.viewportSize().width / 2, 400);
  await page.mouse.wheel(0, 400);
  // A list that is still growing can move away from under the finger.
  for (let tries = 0; tries < 5 && !(await page.evaluate(() => heard.size)); tries++) { await tap(page, music.playing); await page.waitForTimeout(3000); }
  await playFrom(page, seconds);
}
/** The front page shows things as they come into view. */
async function scrollThrough(page) {
  const height = await page.evaluate(() => document.documentElement.scrollHeight);
  for (let y = 0; y < height; y += 500) { await page.mouse.wheel(0, 500); await page.waitForTimeout(120); }
  await page.evaluate(() => scrollTo(0, 0));
}

/** What the Windows app puts around its page (apps/desktop/src/preload.cjs), without Windows. */
const windowsBridge = (session) => {
  const secrets = new Map([["mint.listener", session]]), nothing = () => () => {};
  window.mintDesktop = {
    records: [], settings: { tray: true, startup: false, discord: false }, name: "Robin’s PC", version: "1.0.0", files: "mint-app://app/kept/", free: 1e11, link: null,
    saveRecords() {}, secret: async (name, value) => value === undefined ? secrets.get(name) ?? null : (value === null ? secrets.delete(name) : secrets.set(name, value), null),
    fileNow: (name) => name === "size" ? 0 : name === "read" ? new Uint8Array() : false,
    file: async (name, uri) => { if (name === "info") return { exists: false, uri, isDirectory: false }; if (name === "free") return 1e11; if (name === "download") throw new Error("Nothing is kept for the pictures."); },
    saveAs: async () => false, player() {}, change() {}, window() {}, update: async () => {}, onCommand: nothing, onLink: nothing, onSmall: nothing,
  };
};
/** The three buttons Windows draws in the corner that the page keeps free. */
const windowButtons = () => addEventListener("DOMContentLoaded", () => {
  const corner = document.createElement("div");
  corner.style.cssText = "position:fixed;top:0;right:0;z-index:9;display:flex;pointer-events:none";
  corner.innerHTML = ["M0 5h10", "M.5.5h9v9h-9z", "M0 0l10 10M10 0L0 10"].map((line) => `<svg width="46" height="44" viewBox="-18 -17 46 44" fill="none" stroke="#f5f7f6"><path d="${line}"/></svg>`).join("");
  document.body.append(corner);
});
/** Every sound the page makes, also the ones that are in no document. */
const hearAll = () => {
  window.heard = new Set();
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () { heard.add(this); return play.call(this); };
};
/** Android writes in Roboto. The app asks for the system's own type, whose first name this is. */
const roboto = () => addEventListener("DOMContentLoaded", () => {
  const style = document.createElement("style");
  style.textContent = `@font-face{font-family:-apple-system;font-weight:100 900;src:url(/fonts/roboto-latin-wght-normal.woff2) format("woff2")}`;
  document.head.append(style);
});

// ----- the checks -------------------------------------------------------------------------------------------------

/** Until what is on the page has come, then says what is wrong with it. */
async function settled(page) {
  await page.evaluate(() => document.fonts.ready);
  const missing = () => page.evaluate(() => {
    const seen = (node) => { const box = node.getBoundingClientRect(); return box.width > 8 && box.height > 8 && box.bottom > 8 && box.top < innerHeight - 8 && box.right > 8 && box.left < innerWidth - 8 && node.checkVisibility({ opacityProperty: true, visibilityProperty: true }); };
    return [...[...document.images].filter((image) => seen(image) && !(image.complete && image.naturalWidth)).map((image) => `picture ${image.src}`),
      ...[...document.querySelectorAll("svg.lucide-music-2, svg.lucide-music2")].filter((icon) => seen(icon) && !icon.parentElement.querySelector("img")).map((icon) => `no cover at ${icon.closest("a,li,article,section")?.textContent?.slice(0, 60)}`),
      ...[...document.querySelectorAll(".animate-pulse, [aria-busy=true], [role=progressbar]")].filter(seen).map((node) => `still loading: ${node.getAttribute("aria-label") ?? node.className}`)];
  });
  let left = [];
  for (let quiet = 0, round = 0; quiet < 6 && round < 120; round++) { left = await missing(); quiet = left.length ? 0 : quiet + 1; await page.waitForTimeout(250); }
  return left;
}
/** The library has only credited music, so only covers that come straight from a plugin have to be looked up. */
const uncredited = (page) => page.evaluate((known) => [...document.images].filter((image) => { const box = image.getBoundingClientRect(); return box.width && box.bottom > 0 && box.top < innerHeight && box.right > 0 && box.left < innerWidth; })
  .map((image) => new URL(image.currentSrc || image.src, location.href)).filter(({ pathname, searchParams }) => /^\/api\/plugins\/.*\/picture$/.test(pathname) && !known.includes(searchParams.get("url"))).map((url) => `not in credits.json: ${url.searchParams.get("url")}`), [...state.covers, "./logo.png"]);

/** The typefaces the browser really used, not the ones that were asked for. */
async function typefaces(page) {
  const session = await page.context().newCDPSession(page), used = new Map();
  await session.send("DOM.enable"); await session.send("CSS.enable");
  const { root } = await session.send("DOM.getDocument", { depth: 0 });
  const { nodeIds } = await session.send("DOM.querySelectorAll", { nodeId: root.nodeId, selector: "h1,h2,h3,p,a,button,span,label,div[dir=auto]" });
  for (const nodeId of nodeIds.slice(0, 600)) for (const { familyName, glyphCount } of (await session.send("CSS.getPlatformFontsForNode", { nodeId })).fonts) used.set(familyName, (used.get(familyName) ?? 0) + glyphCount);
  return used;
}
const proper = { web: /^Figtree/, front: /^Figtree/, windows: /^Figtree/, phone: /^Roboto/ };

// ----- all of it --------------------------------------------------------------------------------------------------

const cache = join(homedir(), ".cache/ms-playwright");
const shell = existsSync(cache) && readdirSync(cache).filter((name) => /^chromium_headless_shell-\d+$/.test(name)).sort().at(-1);
// Without root, NSS can be unpacked there; see apps/mobile/scripts/web-shots.mjs.
const libs = process.env.MINT_CHROMIUM_LIBS ?? join(homedir(), ".local/chromium-libs/usr/lib/x86_64-linux-gnu");
const browser = await chromium.launch({
  executablePath: process.env.MINT_CHROMIUM ?? (shell ? join(cache, shell, "chrome-headless-shell-linux64/chrome-headless-shell") : undefined),
  args: ["--autoplay-policy=no-user-gesture-required", "--mute-audio"],
  env: { ...process.env, ...(existsSync(libs) ? { LD_LIBRARY_PATH: [libs, process.env.LD_LIBRARY_PATH].filter(Boolean).join(":") } : {}) },
});
/** Always evening, whenever the pictures are taken: a place where it is past eight now. */
const ahead = ((20 - new Date().getUTCHours() + 11 + 24) % 24) - 11;
const timezoneId = ahead ? `Etc/GMT${ahead > 0 ? "-" : "+"}${Math.abs(ahead)}` : "Etc/GMT";

/** The sign-in seed.mjs made. */
function cookieOf(handle) {
  const [name, ...value] = state.cookies[state.members[handle]].split("=");
  return { name, value: value.join("="), url: origin };
}
/** What the app keeps once somebody has signed in (apps/mobile/src/services/client.ts). */
const session = JSON.stringify({ ...state.app, server: appOrigin });

/** A closed page counts as a device that plays for a while, and the next one would send its songs there. */
async function forgotten(handle) {
  const { name, value } = cookieOf(handle);
  for (let round = 0; round < 60; round++) {
    const devices = await (await fetch(`${origin}/api/devices`, { headers: { cookie: `${name}=${value}` } })).json();
    if (!devices.some?.(({ online, state }) => online || state?.playing)) return;
    await new Promise((done) => setTimeout(done, 3000));
  }
}

async function take(picture) {
  const { name, in: where, width, height, scale = 1 } = picture;
  const touch = where === "phone" || name === "landing-phone";
  const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: scale, isMobile: touch, hasTouch: touch, timezoneId, locale: "en-US", colorScheme: "dark", reducedMotion: "reduce" });
  try {
    await context.addInitScript(hearAll);
    await context.addInitScript(() => localStorage.setItem("mint:device-name", "Laptop"));
    if (where === "web") await context.addCookies([cookieOf(picture.as ?? "robin")]);
    if (picture.theme) await context.addInitScript((id) => localStorage.setItem("mint:theme", JSON.stringify({ id, theme: {} })), picture.theme);
    if (where === "windows") { await context.addInitScript(windowsBridge, session); await context.addInitScript(windowButtons); }
    if (where === "phone") { await context.addInitScript(roboto); await context.addInitScript((session) => localStorage.setItem("mint.preview.secure.mint.listener", session), session); }
    await context.route("**/api/player/lyrics/**", (route) => route.fulfill({ json: lyrics }));
    const page = await context.newPage(), problems = [];
    page.setDefaultTimeout(45_000);
    page.on("pageerror", (error) => problems.push(`error in the page: ${error.message}`));
    page.on("console", (message) => { if (message.type() === "error" && !(where === "front" && message.location().url.endsWith("/api/browser-auth/session"))) problems.push(`console: ${message.text()} ${message.location().url}`); });
    const file = join(docs, `${name}.webp`);
    try {
      await picture.take(page);
      problems.push(...await settled(page), ...await uncredited(page));
      // Nothing stays under the mouse, and no message hangs over the page.
      if (!touch) await page.mouse.move(width - 1, height / 2);
      await page.getByRole("status").filter({ hasText: /added|joined|playing/i }).first().waitFor({ state: "hidden", timeout: 10_000 }).catch(() => {});
      const words = await page.evaluate(() => document.body.innerText);
      if (never.test(words)) problems.push(`mustn't be seen: ${never.exec(words)[0]}`);
      const used = await typefaces(page);
      if (!picture.theme) for (const [family, count] of used) if (!proper[where].test(family) && count > 12) problems.push(`${count} letters in ${family}`);
    } catch (error) { problems.push(error.message.split("\n").slice(0, 3).join(" ")); }
    const png = await page.screenshot({ fullPage: !!picture.full });
    let { data, info } = await webp(png, picture.out?.width, 84);
    await sharp(data).toFile(file);
    if (picture.landing) {
      let quality = 84, small;
      do small = await webp(png, picture.landing.width, quality); while (small.data.length > 100_000 && (quality -= 6) > 30);
      await sharp(small.data).toFile(join(landing, `${name}.webp`));
    }
    console.log(`    ${name}: ${info.width}×${info.height}, ${Math.round(data.length / 1024)} KB${problems.length ? `\n      ${[...new Set(problems)].join("\n      ")}` : ""}`);
    return problems.length;
  } finally { for (const page of context.pages()) await page.unrouteAll({ behavior: "ignoreErrors" }); await context.close(); if (where !== "front") await forgotten(picture.as ?? "robin"); }
}
const webp = (png, width, quality) => sharp(png).resize({ width, withoutEnlargement: true }).webp({ quality, effort: 6, smartSubsample: true }).toBuffer({ resolveWithObject: true });

console.log("==> Taking the pictures");
let bad = 0;
for (const picture of pictures) if (await take(picture)) bad++;
await browser.close();
appServer.close(); appServer.closeAllConnections();
if (bad) { console.error(`${bad} of ${pictures.length} pictures have a problem.`); process.exitCode = 1; }
