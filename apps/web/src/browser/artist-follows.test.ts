import assert from "node:assert/strict";
import test from "node:test";
import { followStore } from "./artist-follows";

test("a followed artist can also have everything added, and stays followed when that fails", async () => {
  const calls: { method?: string; body: unknown }[] = [];
  let ok = true;
  const original = globalThis.fetch;
  globalThis.fetch = (async (_url: string, init?: RequestInit) => {
    calls.push({ method: init?.method, body: init?.body ? JSON.parse(String(init.body)) : undefined });
    return new Response("{}", { status: ok ? 200 : 503 });
  }) as typeof fetch;
  try {
    const artist = { id: "UCaaaaaaaaaaaaaaaaaaaaaa", name: "Fixture", thumbnailUrl: null };
    assert.equal(await followStore.toggle(artist), true);
    assert.deepEqual(calls[0], { method: "PUT", body: { name: "Fixture" } });
    ok = false;
    await assert.rejects(followStore.addEverything(artist.id), /Couldn’t add everything/);
    assert.equal(followStore.get(artist.id)?.everything, false);
    await assert.rejects(followStore.toggle(artist), /Couldn’t unfollow/);
    assert.equal(followStore.has(artist.id), true);
    ok = true;
    await followStore.addEverything(artist.id);
    assert.deepEqual(calls.at(-1), { method: "PUT", body: { name: "Fixture", everything: true } });
    assert.equal(followStore.get(artist.id)?.everything, true);
    assert.equal(await followStore.toggle(artist), false);
    assert.equal(followStore.get(artist.id), undefined);
  } finally { globalThis.fetch = original; }
});
