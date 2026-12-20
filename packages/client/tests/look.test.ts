import assert from "node:assert/strict";
import { test } from "node:test";
import { readLook, usualLook } from "../src/look";

test("the player bar is plain unless asked, and saved choices survive new or broken ones", () => {
  assert.equal(usualLook.songParts || usualLook.chorusButton, false);
  for (const nothing of [undefined, null, "x", {}]) assert.deepEqual(readLook(nothing), usualLook);
  assert.deepEqual(readLook({ songParts: true, coverBeat: "no", gone: true }), { ...usualLook, songParts: true });
});
