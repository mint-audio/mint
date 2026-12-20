import test from "node:test";
import assert from "node:assert/strict";
import { HttpError, likeOutbox, offlineSearch, origin, send } from "../src/services/transport.ts";

function store() {
  const records = new Map();
  return { read: key => structuredClone(records.get(key)), write: (key, value) => records.set(key, structuredClone(value)) };
}

test("server selection keeps credentials on the selected origin", async t => {
  assert.equal(origin(" music.example.com/ "), "https://music.example.com");
  assert.equal(origin("http://10.0.2.2:8080"), "http://10.0.2.2:8080");
  for (const unsafe of ["http://music.example.com", "https://u:p@music.example.com", "https://example.com/api", "file:///"]) {
    assert.throws(() => origin(unsafe));
  }
  const fetcher = t.mock.method(globalThis, "fetch", async () => Response.json({ ok: true }));
  for (const path of ["//other.example.com/api/music/home", "/api/admin/accounts", "/api/../outside"]) {
    await assert.rejects(send("https://music.example.com", path, "GET", undefined, "fixture"), /endpoint/);
  }
  assert.equal(fetcher.mock.callCount(), 0);
  await send("https://music.example.com", "/api/music/likes/id", "PUT", undefined, "fixture");
  const [, options] = fetcher.mock.calls[0].arguments;
  assert.equal(options.headers.Authorization, "Bearer fixture");
  assert.equal(options.credentials, "omit");
  assert.equal(options.redirect, "error");
});

test("offline likes survive restart, coalesce and retry on reconnection", async () => {
  const storage = store();
  const offline = likeOutbox(storage, async () => { throw new TypeError("offline"); }, assert.fail);
  offline.set("one", true);
  offline.set("one", false);
  offline.set("two", true);
  await offline.flush();
  const sent = [];
  const restored = likeOutbox(storage, async (...args) => sent.push(args), assert.fail);
  await Promise.all([restored.flush(), restored.flush()]);
  assert.deepEqual(sent, [["one", false], ["two", true]]);
  assert.deepEqual(restored.pending(), {});
});

test("a response to an older tap does not clear a new intent", async () => {
  const sent = [];
  const refused = [];
  const box = likeOutbox(store(), async (id, on) => {
    sent.push(on);
    if (on) box.set(id, false);
    throw new HttpError(403, "unavailable");
  }, (...args) => refused.push(args));
  box.set("song", true);
  await box.flush();
  assert.deepEqual(sent, [true, false]);
  assert.deepEqual(refused, [["song", false]]);
  assert.deepEqual(box.pending(), {});
});

test("local search matches title, artist and album together without network access", () => {
  const tracks = [{ title: "Daylight", artist: "Oaks", album: "Clouds" }, { title: "Daylight", artist: "Someone else" }];
  assert.deepEqual(offlineSearch(tracks, " oak  DAY cloud "), tracks.slice(0, 1));
  assert.deepEqual(offlineSearch(tracks, ""), tracks);
});
