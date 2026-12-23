import assert from "node:assert/strict";
import test from "node:test";
import { forgetRecent, recall, recentFor, rememberLater } from "../src/lib/recent";
import { lastMusic, musicRequest } from "../src/lib/music-client";

const later = (key: string, value: unknown) => rememberLater()(key, value);

test("pages come back for the same listener only", () => {
  recentFor(undefined);
  later("home", 1);
  assert.equal(recall("home"), undefined, "nobody is signed in");
  recentFor("ada"); later("home", 1);
  recentFor("ada");
  assert.equal(recall("home"), 1);
  const slow = rememberLater();
  recentFor("bob");
  assert.equal(recall("home"), undefined);
  slow("home", 1);
  assert.equal(recall("home"), undefined, "an answer for the one before");
});

test("a change forgets what it made wrong", () => {
  recentFor("ada");
  const fill = () => { later("home", 1); later("collections", {}); later("collections/1?page=0", { rules: null }); later("collections/2?page=0", { rules: {} }); later("likes?page=0", 1); };
  fill(); forgetRecent("likes/1");
  assert.deepEqual(["home", "collections", "collections/1?page=0", "collections/2?page=0", "likes?page=0"].map((key) => recall(key) !== undefined), [false, true, true, false, false]);
  fill(); forgetRecent("collections/1");
  assert.equal(recall("collections"), undefined);
  for (let n = 0; n < 70; n++) later(`${n}`, n);
  assert.deepEqual([recall("9"), recall("10")], [undefined, 10]);
});

test("a music answer is there the next time, but not one from before a change", async () => {
  recentFor("cy");
  const real = globalThis.fetch, waiting: ((body: object) => void)[] = [];
  globalThis.fetch = (() => new Promise((resolve) => waiting.push((body) => resolve(Response.json(body))))) as typeof fetch;
  try {
    const old = musicRequest("collections"), change = musicRequest("collections/1", "PATCH", {});
    waiting[0]!({ old: true }); waiting[1]!({ id: "1" });
    await Promise.all([old, change]);
    assert.equal(lastMusic("collections"), undefined);
    const next = musicRequest("collections");
    waiting[2]!({ old: false });
    await next;
    assert.deepEqual(lastMusic("collections"), { old: false });
  } finally { globalThis.fetch = real; }
});
