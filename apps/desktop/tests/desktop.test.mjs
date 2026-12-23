import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { EventEmitter } from "node:events";
import { mkdtempSync, mkdirSync, readFileSync, existsSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { activity, createDiscord, frame } from "../src/discord.mjs";
import { createFiles } from "../src/files.mjs";
import { inside, range, serve } from "../src/page.mjs";
import { createRecords } from "../src/records.mjs";
import { bearers, isStudio } from "../src/requests.mjs";
import { createSettings } from "../src/settings.mjs";
import { createUpdates, signed } from "../src/updates.mjs";

const folder = t => { const path = mkdtempSync(join(tmpdir(), "mint-desktop-")); t.after(() => rmSync(path, { recursive: true, force: true })); return path; };

test("a path never leaves its folder", () => {
  assert.equal(inside("/page", "/a/b.js"), "/page/a/b.js");
  for (const path of ["/../secret", "/%2e%2e/secret", "/..%2fsecret", "/../page-other/x", "/a\\..\\..\\b", "/C:/x", "/%00", "/%"]) assert.equal(inside("/page", path), undefined, path);
});

test("parts of a file", () => {
  assert.equal(range(null, 10), undefined);
  assert.deepEqual(range("bytes=2-", 10), { start: 2, end: 9 });
  assert.deepEqual(range("bytes=2-99", 10), { start: 2, end: 9 });
  assert.deepEqual(range("bytes=-3", 10), { start: 7, end: 9 });
  assert.equal(range("bytes=10-", 10), null);
});

test("the page and kept files are served, with rules only for the page", async t => {
  const root = folder(t), page = join(root, "page"), kept = join(root, "kept");
  mkdirSync(page); mkdirSync(kept);
  writeFileSync(join(page, "index.html"), "hello"); writeFileSync(join(kept, "song"), "0123456789"); writeFileSync(join(root, "secret"), "no");
  const answer = (path, headers) => serve(page, kept)(new Request(`mint-app://app${path}`, { headers }));
  const home = await answer("/");
  assert.equal(await home.text(), "hello");
  assert.match(home.headers.get("content-security-policy"), /script-src 'self'/);
  const part = await answer("/kept/song", { Range: "bytes=3-5" });
  assert.deepEqual([part.status, await part.text(), part.headers.get("content-range")], [206, "345", "bytes 3-5/10"]);
  assert.equal((await answer("/kept/..%2Fsecret")).status, 404);
  assert.equal((await answer("/kept/song", { Range: "bytes=20-" })).status, 416);
});

test("files are kept inside Mint's folder only", async t => {
  const root = folder(t), files = createFiles(join(root, "files"), async () => new Response("song", { headers: { "Content-Type": "audio/mpeg" } }));
  const at = `${files.address}documents/a/song`;
  const got = await files.later("download", "https://mint.test/x", at, {});
  assert.deepEqual([got.status, got.mimeType, files.now("size", at)], [200, "audio/mpeg", 4]);
  assert.equal((await files.later("info", at)).exists, true);
  for (const bad of ["file:///etc/passwd", `${files.address}../../x`, files.address]) assert.throws(() => files.now("remove", bad));
  assert.throws(() => files.now("constructor"));
});

test("the sign-in goes only to the server it belongs to", () => {
  const known = bearers();
  known.dress("https://mint.test/api/player/session", { Authorization: "Bearer ma_one", Origin: "mint-app://app", Cookie: "a=b" });
  const song = known.dress("https://mint.test/api/player/audio/1", { Range: "bytes=0-", "Sec-Fetch-Mode": "no-cors" });
  assert.deepEqual(song, { Range: "bytes=0-", Authorization: "Bearer ma_one", Origin: "https://mint.test" });
  assert.deepEqual(known.signIn("https://mint.test/api/app-auth/studio"), { Authorization: "Bearer ma_one" });
  assert.deepEqual(known.signIn("https://other.test/api/app-auth/studio"), {});
  assert.equal(known.dress("https://other.test/api/player/audio/1", {}).Authorization, undefined);
  assert.equal(known.dress("http://mint.test/api/player/audio/1", {}).Authorization, undefined);
  assert.deepEqual(known.dress("https://pictures.test/a.jpg", { Referer: "x" }), {});
});

test("only pages of plugins open inside the app", () => {
  for (const good of ["https://mint.test/app/mix", "https://mint.test/app/mix/1", "https://mint.test/app/plugin/a/b", "https://mint.test/app/plugin/a/b/c.d", "https://mint.test/api/app-auth/studio?to=%2Fapp%2Fmix", "https://mint.test/api/app-auth/studio"]) assert.ok(isStudio(good), good);
  for (const bad of ["https://mint.test/app/mixed", "https://mint.test/app/plugin/a", "https://mint.test/app/plugin/../admin", "https://mint.test/", "file:///app/mix", "javascript:1", "https://mint.test/app/mix/../admin"]) assert.ok(!isStudio(bad), bad);
});

test("records and settings come back", t => {
  const root = folder(t), file = join(root, "mint.db");
  let records = createRecords(file);
  records.write([["s", "a", "1"], ["s", "b", "2"], ["t", "a", "3"], ["s", "a", null], ["s", "get:/api/search?kind=x&q=sol&size=5", "4"]]);
  records.close(); records = createRecords(file);
  assert.deepEqual(records.all(), [["s", "b", "2"], ["t", "a", "3"]], "answers to a search are cleared");
  records.write([["u", "get:/api/library?q=", "5"], ["u", "get:/api/lyrics/q", "6"]]);
  records.close(); records = createRecords(file);
  assert.equal(records.all().length, 4);
  assert.deepEqual(records.all().slice(2), [["answers:u", "/api/library?q=", "0|5"], ["answers:u", "/api/lyrics/q", "0|6"]], "answers from before 3.17 are kept apart");
  records.write([["answers:u", null]]);
  records.write([["s", null]]);
  assert.equal(records.all().length, 1);
  records.close();
  const path = join(root, "settings.json");
  createSettings(path).change({ tray: false, other: 1 });
  assert.equal(createSettings(path).all().tray, false);
  assert.equal("other" in JSON.parse(readFileSync(path, "utf8")), false);
});

test("Discord is told about a song once, and only when a song plays", () => {
  const now = { title: "A", artist: "Somebody", playing: true, position: 10, duration: 100, discord: "123456789012345678" };
  assert.equal(activity({ ...now, playing: false }), null);
  const shown = activity(now, 50_000);
  assert.deepEqual(shown.timestamps, { start: 40_000, end: 140_000 });
  assert.ok(shown.details.length >= 2, "Discord refuses shorter texts");
  const sent = [], pipe = Object.assign(new EventEmitter(), { write: data => sent.push(data), destroy() {} });
  const discord = createDiscord({ connect: () => pipe, pause: 1 });
  discord.show({ ...now, discord: undefined });
  assert.equal(pipe.listenerCount("connect"), 0, "never without an application");
  discord.show(now);
  pipe.emit("connect");
  assert.deepEqual(sent.map(data => data.readUInt32LE(0)), [0]);
  pipe.emit("data", frame(1, { evt: "READY" }));
  discord.show(now);
  assert.equal(sent.length, 2);
  const told = JSON.parse(sent[1].subarray(8));
  assert.deepEqual([told.cmd, told.args.activity.type], ["SET_ACTIVITY", 2]);
  discord.stop();
});

test("an update installs only when it is newer, whole and signed by the same builder", async t => {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519"), key = publicKey.export({ type: "spki", format: "der" }).toString("base64");
  const bytes = Buffer.from("installer"), hash = createHash("sha256").update(bytes).digest("hex");
  const good = { build: 8, bytes: bytes.length, signature: sign(null, signed(8, hash), privateKey).toString("base64") };
  const attempt = async (windows, served = bytes) => {
    const path = folder(t), launched = [];
    let left = false;
    const updates = createUpdates({ own: { build: 7, key }, folder: path, quit: () => { left = true; }, launch: file => launched.push(file),
      fetch: async url => url.endsWith("/windows") ? new Response(served) : Response.json({ windows }) });
    const error = await updates.install("https://mint.test/").then(() => "", problem => problem.message);
    assert.equal(left, launched.length === 1);
    assert.equal(existsSync(join(path, "mint-setup.exe")), left, "nothing stays behind after a refusal");
    return error || "installed";
  };
  assert.equal(await attempt(good), "installed");
  assert.match(await attempt({ ...good, build: 7 }), /already the newest/);
  assert.match(await attempt({ ...good, build: 9 }), /wasn’t made by/);
  assert.match(await attempt(good, Buffer.from("other one")), /wasn’t made by/);
  assert.match(await attempt(good, Buffer.from("much longer than said")), /isn’t complete/);
  assert.match(await attempt({ ...good, signature: undefined }), /wasn’t made by/);
});
