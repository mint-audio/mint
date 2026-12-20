// A browser showing and controlling a phone that is playing, against a fixture server. Build apps/web first, then:
//   MINT_E2E_PLAYWRIGHT=/path/to/playwright/index.mjs [MINT_E2E_CHROMIUM=…] [MINT_E2E_SHOTS=folder] node tests/remote-queue.e2e.mjs
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const modulePath = process.env.MINT_E2E_PLAYWRIGHT;
if (!modulePath) throw new Error("Set MINT_E2E_PLAYWRIGHT to a Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(modulePath)).href);
const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "dist");
const id = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const titles = ["Harbour Lights", "Paper Planes", "Slow Tide", "Night Bus", "Glass Garden"];
const song = (n) => ({ id: id(n), type: "track", title: titles[n - 1], artist: "Fixture Artist", album: "Fixture Album", duration: 200_000 });
const user = { id: id(900), name: "Listener", email: "listener@example.test", role: "user", status: "active" };
const tab = id(901), phone = id(902);
let queue = [1, 2, 3, 4], current = 0, playing = true, volume = 60, startedAt = Date.now() - 20_000, refuse = false, queueDown = false, tabState;
const commands = [], moves = [];

function run({ action, value, edit }) {
  commands.push({ action, value, edit });
  if (action === "volume") volume = value;
  if (action === "pause") playing = false;
  if (action !== "queue-edit") return;
  const n = Number(edit.trackId?.slice(-12));
  if (edit.action === "append") queue.splice(edit.next ? current + 1 : queue.length, 0, n);
  if (edit.action === "clear") queue = queue.slice(0, current + 1);
  if (edit.action === "play") { current = edit.index; startedAt = Date.now(); }
  if (edit.action === "remove") queue.splice(edit.index, 1);
  if (edit.action === "move") { queue.splice(edit.index, 1); queue.splice(edit.before > edit.index ? edit.before - 1 : edit.before, 0, n); }
}
const bodyOf = async (request) => { let text = ""; for await (const part of request) text += part; return JSON.parse(text || "{}"); };
const server = createServer(async (request, response) => {
  const path = new URL(request.url, "http://fixture").pathname;
  const reply = (status, body) => { response.writeHead(status, { "content-type": "application/json" }); response.end(JSON.stringify(body)); };
  try {
    if (path === "/api/browser-auth/session") return reply(200, { user });
    if (path === "/api/player/session") return reply(200, { memberId: user.id });
    if (path === "/api/devices" && request.method === "POST") { tabState = (await bodyOf(request)).state; return reply(201, { id: tab, token: "fixture" }); }
    if (path === "/api/devices") {
      const seen = new Date().toISOString(), state = { playing, time: (Date.now() - startedAt) / 1000, duration: 200, volume, trackId: id(queue[current]), shuffle: false, repeat: 0, queueLength: queue.length };
      return reply(200, [...(tabState ? [{ id: tab, name: "Web player", kind: "web", online: true, lastSeenAt: seen, state: { ...tabState, queue: undefined, queueLength: 0 } }] : []),
        { id: phone, name: "Pixel", kind: "native", online: true, lastSeenAt: seen, state }]);
    }
    if (path === `/api/devices/${phone}/queue`) return queueDown ? reply(503, { error: "down" }) : reply(200, { index: current, total: queue.length, trackIds: queue.slice(current).map(id) });
    if (path === `/api/devices/${phone}/commands`) {
      const command = await bodyOf(request);
      if (!refuse) run(command);
      return reply(202, { id: id(refuse ? 999 : 903) });
    }
    if (path === "/api/devices/transfer") { moves.push((await bodyOf(request)).destinationId); return reply(202, { id: id(903), sourceId: phone }); }
    if (path === "/api/devices/complete-transfer") return reply(202, { id: id(903) });
    if (path.startsWith("/api/devices/commands/")) return reply(200, path.endsWith(id(999)) ? { status: "failed", error: "The queue changed. Try again." } : { status: "succeeded" });
    if (path === `/api/devices/${tab}/poll`) { await new Promise((done) => setTimeout(done, 1000)); return reply(200, { command: null }); }
    if (path === "/api/player/items") return reply(200, { items: (await bodyOf(request)).ids.map((value) => song(Number(value.slice(-12)))) });
    if (path.startsWith("/api/player/lyrics/")) return reply(200, { offsetMs: 0, source: "Fixture", lyrics: {
      source: "LRCLIB", instrumental: false, plainLyrics: null, syncedLyrics: `[00:00.00]First line of ${titles[Number(path.slice(-12)) - 1]}\n[01:30.00]Second line` } });
    if (path === "/api/player/catalog") return reply(200, { items: [song(5)], total: 1, start: 0 });
    if (path.startsWith("/api/")) return reply(404, { error: "Fixture route unavailable." });
    const asset = /^\/assets\/(app-[A-Za-z0-9]+\.(js|css))$/.exec(path);
    response.writeHead(200, { "content-type": asset ? asset[2] === "js" ? "text/javascript" : "text/css" : "text/html" });
    response.end(await readFile(asset ? join(dist, "assets", asset[1]) : join(dist, "index.html")));
  } catch (error) { console.error(error); response.writeHead(500); response.end(); }
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const origin = `http://127.0.0.1:${server.address().port}`;
const browser = await chromium.launch({ executablePath: process.env.MINT_E2E_CHROMIUM, args: ["--mute-audio"] });
try {
  const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const shot = (name) => process.env.MINT_E2E_SHOTS && page.screenshot({ path: join(process.env.MINT_E2E_SHOTS, `${name}.png`) });
  const until = async (check, what) => { for (let i = 0; i < 60; i++) { if (check()) return; await page.waitForTimeout(100); } assert.fail(what); };
  await page.goto(`${origin}/app/library`);
  const bar = page.getByRole("region", { name: "Music player" });
  await bar.getByText("Playing on Pixel").waitFor();

  await bar.getByRole("button", { name: "Queue" }).click();
  const panel = page.getByRole("complementary", { name: "Queue" });
  const order = () => panel.getByRole("button", { name: /^Play / }).allTextContents();
  await panel.getByText("3 songs").waitFor();
  assert.deepEqual(await order(), ["Paper Planes", "Slow Tide", "Night Bus"]);
  await shot("queue");
  await panel.getByRole("button", { name: "Move Night Bus", exact: true }).press("ArrowUp");
  assert.deepEqual(await order(), ["Paper Planes", "Night Bus", "Slow Tide"], "the move shows before the phone answers");
  await until(() => queue.join() === "1,2,4,3", "the phone's queue was reordered");
  await panel.getByRole("button", { name: "More options for Slow Tide" }).click();
  await page.getByRole("menuitem", { name: "Remove from queue" }).click();
  await until(() => queue.join() === "1,2,4", "the menu removed the song on the phone");
  await page.getByRole("button", { name: "More options for Glass Garden" }).first().evaluate((button) => button.click()); // The panel covers it.
  await page.getByRole("menuitem", { name: "Play next" }).click();
  await until(() => queue.join() === "1,5,2,4", "a song from the library joined the phone's queue");
  await panel.getByRole("button", { name: "Play Glass Garden" }).waitFor();
  refuse = true;
  await panel.getByRole("button", { name: "Remove Glass Garden from queue" }).click();
  await page.getByText("The queue changed. Try again.").waitFor();
  await panel.getByRole("button", { name: "Play Glass Garden" }).waitFor();
  refuse = false;
  await panel.getByRole("button", { name: "Play Glass Garden" }).click();
  await until(() => current === 1, "the phone jumped to the song");
  await bar.getByRole("link", { name: "Glass Garden" }).waitFor();

  await bar.getByRole("button", { name: "Devices" }).click();
  const picker = page.getByRole("dialog", { name: "Connect to a device" });
  await picker.getByText("Glass Garden · Fixture Artist").waitFor();
  await picker.getByRole("button", { name: /^This browser/ }).waitFor();
  await shot("picker");
  const slider = picker.getByRole("slider", { name: "Pixel volume" });
  commands.length = 0;
  await slider.focus();
  for (let i = 0; i < 12; i++) await page.keyboard.press("ArrowRight");
  assert.equal(await slider.inputValue(), "72", "the slider stays where it was put");
  await until(() => volume === 72, "the phone reached the last volume");
  await picker.getByRole("button", { name: /^This browser/ }).click();
  await page.getByText("Playing on This browser").waitFor();
  assert.deepEqual(moves, [tab]);
  await picker.waitFor({ state: "hidden" });

  await bar.getByRole("button", { name: "Lyrics" }).click();
  await page.getByText("First line of Glass Garden").waitFor();
  await page.getByRole("button", { name: /Second line/ }).click();
  await until(() => commands.some((command) => command.action === "seek" && command.value === 90), "a lyric line seeks on the phone");
  await page.goto(`${origin}/app/now-playing?tab=queue`);
  const tabpanel = page.getByRole("tabpanel", { name: "Queue" });
  await tabpanel.getByText("2 songs").waitFor();
  queueDown = true;
  await tabpanel.getByText("Can’t reach the queue on Pixel. Trying again…").waitFor();
  queueDown = false;
  await tabpanel.getByText("Can’t reach the queue on Pixel. Trying again…").waitFor({ state: "hidden" });
  await tabpanel.getByRole("button", { name: "Clear upcoming" }).click();
  await tabpanel.getByText("Your queue is empty.").waitFor();
  await until(() => queue.length === 2 && playing, "clearing keeps the phone playing");
  await shot("now-playing");
  assert.deepEqual(errors, []);
  console.log("remote queue: ok");
} catch (error) {
  if (process.env.MINT_E2E_SHOTS) await browser.contexts()[0]?.pages()[0]?.screenshot({ path: join(process.env.MINT_E2E_SHOTS, "failed.png") });
  throw error;
} finally { await browser.close(); server.close(); }
