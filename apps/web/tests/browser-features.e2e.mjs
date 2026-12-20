// A plugin that is a whole feature, pressed for real: one press asks once, questions can be refused, and news arrives by itself.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";
import postcss from "postcss";
import tailwind from "@tailwindcss/postcss";

if (!process.env.MINT_E2E_PLAYWRIGHT) throw new Error("Set MINT_E2E_PLAYWRIGHT to a Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(process.env.MINT_E2E_PLAYWRIGHT)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), ".."), source = join(web, "src");
const bundle = await build({ absWorkingDir: web, entryPoints: [join(source, "browser/main.tsx")], bundle: true, write: false, format: "iife", platform: "browser", target: ["es2022"], jsx: "automatic", define: { "process.env.NODE_ENV": JSON.stringify("production") } });
const globals = join(source, "browser/globals.css"), style = (await postcss([tailwind({ base: source })]).process(await readFile(globals, "utf8"), { from: globals })).css;
const script = bundle.outputFiles[0].text;
const user = { id: "00000000-0000-4000-8000-000000000001", name: "Ada", email: "ada@example.test", role: "user", status: "active" };
const page1 = (id, name, menu = false) => ({ id, name, icon: "flower", menu, admin: false });
const feature = { id: "garden", name: "Song Garden", icon: "flower", colors: ["#1f8f5f", "#e8a93a"], on: true, pages: [page1("bed", "Bed", true), page1("plant", "Plant")], home: true, panel: null, actions: [], notices: true, unseen: 0 };
const browser = await chromium.launch({ headless: true, ...(process.env.MINT_E2E_CHROMIUM_PATH ? { executablePath: process.env.MINT_E2E_CHROMIUM_PATH } : {}) });
try {
  for (const viewport of [{ width: 1280, height: 900 }, { width: 390, height: 844 }]) {
    const context = await browser.newContext({ viewport }), page = await context.newPage(), acts = [];
    let member = user, quick = true, mine = { on: true, notices: true, knows: [], fields: [{ id: "many", kind: "number", label: "Many", min: 1, max: 9, value: 4 }, { id: "word", kind: "secret", label: "Secret word", saved: true }, { id: "auto", kind: "switch", label: "By itself", value: true }] };
    const kept = [];
    let features = [feature], plants = 12, down = false, live, sessions = 0;
    const bed = () => ({ title: "Bed", blocks: [
      { kind: "hero", title: `${plants} plants`, buttons: [{ label: "Water", tone: "main", tap: { act: "water" } }, { label: "Dig up", tone: "danger", tap: { act: "dig", ask: { title: "Dig it up?", yes: "Yes, dig", danger: true } } }, { label: "Magic word", tap: { sheet: { title: "The magic word", blocks: [{ kind: "form", act: "word", button: "Say it", fields: [{ id: "word", kind: "text", label: "Word" }] }] } } }] },
      { kind: "rows", rows: [{ title: "Keep it warm", switch: { on: true, act: "warm" } }, { title: "Tulip", tap: { page: "plant", item: "p1" } }] },
      { kind: "cards", as: "shelf", cards: Array.from({ length: 8 }, (_, at) => ({ title: `Seed ${at}`, icon: "flower" })) },
      { kind: "buttons", buttons: [{ label: "Look", tap: { sheet: { title: "One plant", blocks: [{ kind: "rows", rows: [{ title: "To the tulip", tap: { page: "plant", item: "p1" } }] }, { kind: "buttons", buttons: [{ label: "Go there", tap: { page: "plant", item: "p1" } }] }] } } }] }] });
    await page.routeWebSocket(/\/ws\?/, (socket) => { live = socket; socket.onMessage((message) => { if (message === "ping") socket.send('{"type":"pong"}'); }); });
    await page.route("**/*", async (route) => {
      const request = route.request(), { pathname } = new URL(request.url());
      const reply = (status, data) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(data) });
      if (pathname === "/browser.js") return route.fulfill({ status: 200, contentType: "text/javascript; charset=utf-8", body: script });
      if (pathname === "/browser.css") return route.fulfill({ status: 200, contentType: "text/css; charset=utf-8", body: style });
      if (pathname === "/api/browser-auth/session") { sessions++; return reply(200, { user: member, sources: [], features }); }
      if (pathname === "/api/realtime/ticket") return reply(200, { ticket: "one" });
      if (pathname === "/api/features/garden/screen/bed") return down ? reply(424, { error: "Song Garden isn’t answering right now." }) : reply(200, bed());
      if (pathname === "/api/features/garden/screen/plant/p1") return reply(200, { title: "Tulip", blocks: [{ kind: "text", text: "A red one. [Seeds](https://seeds.example/a)" }, { kind: "buttons", buttons: [{ label: "Throw away", tap: { act: "gone" } }] }] });
      if (pathname === "/api/features/garden/settings") {
        if (request.method() === "PUT") { kept.push(request.postDataJSON().values); if (!quick) await new Promise((done) => setTimeout(done, 400)); }
        return reply(200, mine);
      }
      if (pathname === "/api/features/home") return reply(200, { cards: [{ feature: "garden", card: { title: "The gardens of everybody are waiting for some rain today", tap: { page: "bed" } } }] });
      if (pathname === "/api/music/home") return reply(200, { quickPicks: [], shelves: [], mixes: [] });
      if (pathname === "/api/features/garden/act") {
        const body = request.postDataJSON();
        acts.push(body);
        await new Promise((done) => setTimeout(done, 250));
        if (body.act === "warm") return reply(422, { error: "The sun has gone down." });
        if (body.act === "word" && body.input.word !== "open") return reply(422, { error: "That isn’t it.", field: "word" });
        if (body.act === "gone") return reply(200, { do: [{ page: "bed", instead: true }] });
        return reply(200, { say: body.act === "word" ? "The gate opens." : "Watered.", close: true });
      }
      if (pathname.startsWith("/api/")) return reply(503, { error: "Unavailable." });
      return route.fulfill({ status: 200, contentType: "text/html; charset=utf-8", body: '<!doctype html><link rel="stylesheet" href="/browser.css"><meta name="viewport" content="width=device-width"><div id="root"></div><script src="/browser.js"></script>' });
    });
    await page.goto("https://mint.test/app/plugin/garden/bed");
    await page.getByRole("heading", { name: "12 plants" }).waitFor();

    // Twice in a row asks once.
    const water = page.getByRole("button", { name: "Water", exact: true });
    await water.evaluate((button) => { button.click(); button.click(); });
    await page.getByText("Watered.").waitFor();
    assert.deepEqual(acts.map(({ act, from }) => [act, from.place, from.page]), [["water", "page", "bed"]]);
    assert.match(acts[0].press, /^[0-9a-f-]{36}$/);

    // A question can be refused.
    await page.getByRole("button", { name: "Dig up" }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
    assert.equal(acts.length, 1);
    await page.getByRole("button", { name: "Dig up" }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Yes, dig" }).click();
    await assert.doesNotReject(page.waitForFunction(() => !document.querySelector("dialog[open]")));
    assert.equal(acts.at(-1).act, "dig");

    // A switch that the plugin refuses moves back and says why.
    const warm = page.getByRole("switch", { name: "Keep it warm" });
    await warm.click();
    assert.equal(await warm.getAttribute("aria-checked"), "false", "it moves at once");
    await page.getByText("The sun has gone down.").first().waitFor();
    assert.equal(await warm.getAttribute("aria-checked"), "true");

    // What is wrong with a field is said under it, and the sheet closes when it is right.
    await page.getByRole("button", { name: "Magic word" }).click();
    const sheet = page.getByRole("dialog"), word = sheet.getByLabel("Word");
    await word.fill("please"); await sheet.getByRole("button", { name: "Say it" }).click();
    await sheet.getByText("That isn’t it.").waitFor();
    assert.equal(await word.getAttribute("aria-invalid"), "true");
    assert.equal(await word.inputValue(), "please");
    await word.fill("open"); await sheet.getByRole("button", { name: "Say it" }).click();
    await page.getByText("The gate opens.").waitFor();
    await sheet.waitFor({ state: "detached" });

    // The plugin says that something changed.
    plants = 13; live.send(JSON.stringify({ type: "feature", data: { id: "garden", changed: ["bed"] } }));
    await page.getByRole("heading", { name: "13 plants" }).waitFor();
    // While it is down, what was there stays.
    down = true; live.send(JSON.stringify({ type: "feature", data: { id: "garden", changed: ["bed"] } }));
    await page.getByText("Song Garden isn’t answering right now.").waitFor();
    assert.ok(await page.getByRole("heading", { name: "13 plants" }).isVisible());
    down = false; await page.getByRole("button", { name: "Try again" }).click();
    await page.getByText("Song Garden isn’t answering right now.").waitFor({ state: "detached" });

    // A message leads to its page.
    live.send(JSON.stringify({ type: "feature", data: { id: "garden", notice: { id: 7, title: "Your tulip blooms", page: "plant", item: "p1" } } }));
    await page.getByText("Your tulip blooms").waitFor();
    await page.getByRole("button", { name: "Open", exact: true }).click();
    await page.getByText("A red one.").waitFor();
    assert.equal(new URL(page.url()).pathname, "/app/plugin/garden/plant/p1");

    // What the plugin writes may lead to another site, which is asked first.
    await page.getByRole("link", { name: "Seeds" }).click();
    await page.getByRole("dialog").getByText("Open seeds.example?").waitFor();
    await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
    await page.getByRole("dialog").waitFor({ state: "detached" });

    // Leaving from a sheet closes it, and a page that is gone isn't there when going back.
    await page.goto("https://mint.test/app/plugin/garden/bed");
    const row = page.locator(".feature-page ul.feature-grid");
    await row.waitFor();
    assert.equal(await row.evaluate((list) => list.scrollWidth > list.clientWidth + 100 && list.clientHeight < 400), viewport.width < 768, "sideways on a phone, beside each other otherwise");
    await page.getByRole("button", { name: "Look", exact: true }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Go there" }).click();
    await page.getByText("A red one.").waitFor();
    await page.getByRole("dialog").waitFor({ state: "detached" });
    const entries = await page.evaluate(() => history.length);
    await page.getByRole("button", { name: "Throw away" }).click();
    await page.getByRole("heading", { name: "13 plants" }).waitFor();
    assert.deepEqual([new URL(page.url()).pathname, await page.evaluate(() => [history.length, history.state])], ["/app/plugin/garden/bed", [entries, null]], "the same entry as before");

    // Nothing is heard while the connection is away, so everything is looked at again.
    plants = 14; await live.close();
    await page.getByRole("heading", { name: "14 plants" }).waitFor();

    // Settings: a number can be emptied, a secret goes only when asked, and the keyboard stays where it is.
    await page.goto("https://mint.test/app/settings?section=plugins");
    const many = page.getByLabel("Many"), secret = page.getByLabel("Secret word", { exact: true });
    quick = false; await secret.fill("a"); await secret.fill(""); await many.fill(""); await many.press("Enter");
    await page.getByRole("button", { name: "Saving…" }).waitFor();
    assert.ok(await many.evaluate((input) => input === document.activeElement && !input.disabled));
    await page.getByRole("button", { name: "Save", exact: true }).waitFor();
    assert.deepEqual(kept, [{ many: null }]);
    await page.getByRole("button", { name: "Remove: Secret word" }).click();
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await page.getByRole("button", { name: "Remove: Secret word" }).waitFor();
    assert.deepEqual(kept[1], { many: 4, word: null });

    // Home without any music has the plugin's card, and no theme cuts its title.
    await page.goto("https://mint.test/app");
    const card = page.locator(".feature-card", { hasText: "The gardens of everybody" });
    await card.waitFor();
    for (const look of ["blocks", "desktop95", "pocket"]) {
      await page.evaluate((name) => { document.documentElement.dataset.look = name; document.documentElement.dataset.features = "menu"; }, look);
      assert.ok(await card.locator("h2").evaluate((title) => title.scrollHeight <= title.clientHeight + 1 && title.getBoundingClientRect().bottom <= title.parentElement.getBoundingClientRect().bottom && title.getBoundingClientRect().top >= title.parentElement.getBoundingClientRect().top), look);
    }

    // Somebody else in the same tab never sees what was there before.
    await page.goto("https://mint.test/app/plugin/garden/bed");
    await page.getByRole("heading", { name: "14 plants" }).waitFor();
    down = true; member = { ...user, id: "00000000-0000-4000-8000-000000000002", name: "Bo" };
    await page.evaluate(() => window.dispatchEvent(new Event("mint:session-expired")));
    await page.getByText("Song Garden isn’t answering right now.").waitFor();
    assert.equal(await page.getByRole("heading", { name: "14 plants" }).count(), 0);
    down = false;

    // Switched off in the admin portal: the session is read again and the page says so.
    const before = sessions; features = []; live.send(JSON.stringify({ type: "feature", data: { list: true } }));
    await page.getByText("This isn’t here any more.").waitFor();
    assert.ok(sessions > before);
    assert.equal(await page.locator('[data-place="plugin"]').count(), 0);
    await context.close();
  }
  console.log("A feature can be pressed, refused, corrected and switched off, at both widths.");
} finally { await browser.close(); }
