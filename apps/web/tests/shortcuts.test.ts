import assert from "node:assert/strict";
import test from "node:test";
import { playerKey } from "../src/lib/shortcuts";

const free = { space: false, arrows: false };
const press = (key: string, more: Partial<Parameters<typeof playerKey>[0]> = {}) =>
  ({ key, code: key === " " ? "Space" : "", shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, ...more });

test("player keys do what Settings says", () => {
  assert.equal(playerKey(press(" "), free), "toggle");
  assert.equal(playerKey(press("ArrowRight"), free), "forward");
  assert.equal(playerKey(press("ArrowRight", { shiftKey: true }), free), "next");
  assert.equal(playerKey(press("ArrowLeft", { shiftKey: true }), free), "previous");
  assert.equal(playerKey(press("ArrowUp", { shiftKey: true }), free), "louder");
  assert.equal(playerKey(press("M"), free), "mute");
  assert.equal(playerKey(press("l"), free), "like");
});

test("plain up and down scroll, and browser shortcuts stay the browser's", () => {
  assert.equal(playerKey(press("ArrowDown"), free), null);
  assert.equal(playerKey(press("s", { ctrlKey: true }), free), null);
  assert.equal(playerKey(press("l", { metaKey: true }), free), null);
  assert.equal(playerKey(press("ArrowLeft", { altKey: true }), free), null);
});

test("the focused control keeps only the keys it uses", () => {
  assert.equal(playerKey(press(" "), { space: true, arrows: false }), null);
  assert.equal(playerKey(press("ArrowRight", { shiftKey: true }), { space: true, arrows: false }), "next");
  assert.equal(playerKey(press("ArrowRight"), { space: false, arrows: true }), null);
  assert.equal(playerKey(press("m"), { space: false, arrows: true }), "mute");
  assert.equal(playerKey(press("m"), null), null);
});
