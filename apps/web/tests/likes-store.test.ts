import assert from "node:assert/strict";
import test from "node:test";
import { LikesStore } from "../src/components/app/likes-store";

test("blocks load with the likes, follow a refresh and stay put when it fails", async () => {
  let answer: unknown = { likes: ["a"], exclusions: ["b"], excludedArtists: ["night ferry"] };
  const store = new LikesStore((async () => { if (!answer) throw new Error("offline"); return answer; }) as never);
  assert.equal(store.isBlocked({ id: "b" }), false);
  await store.load();
  assert.equal(store.isBlocked({ id: "b" }) && store.isBlocked({ id: "x", artist: "Night Ferry, Guest" }), true);
  answer = null;
  await store.load(true);
  assert.equal(store.isBlocked({ id: "b" }), true);
  answer = { likes: [], exclusions: [], excludedArtists: [] };
  await store.load(true);
  assert.equal(store.isBlocked({ id: "b" }), false);
});

test("a refresh asked for during a load waits for a newer answer", async () => {
  const answers: ((value: unknown) => void)[] = [];
  const store = new LikesStore((() => new Promise((resolve) => answers.push(resolve))) as never);
  void store.load();
  const refreshed = store.load(true);
  answers[0]!({ likes: [], exclusions: [] });
  await new Promise((resolve) => setTimeout(resolve));
  answers[1]!({ likes: [], exclusions: ["b"] });
  await refreshed;
  assert.equal(store.isBlocked({ id: "b" }), true);
});
