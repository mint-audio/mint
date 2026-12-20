import assert from "node:assert/strict";
import test from "node:test";
import { singCopies, type SingCopy } from "../src/sing.ts";

test("a copy is asked for until it is ready, then never again", async () => {
  let time = 0, asked = 0, state: SingCopy = "working";
  const copies = singCopies(async () => { asked++; return { state }; }, () => time);
  assert.equal(await copies.want("a"), "working");
  assert.equal(await copies.want("a"), "working");
  assert.equal(asked, 1);
  time += 2000; state = "ready";
  assert.equal(await copies.want("a"), "ready");
  time += 1e9;
  assert.equal(await copies.want("a"), "ready");
  assert.equal(asked, 2);
  copies.forget("a");
  assert.equal(await copies.want("a"), "failed");
});

test("without an answer Sing stays Basic for a while", async () => {
  let time = 0, asked = 0;
  const copies = singCopies(async () => { asked++; throw new Error("404"); }, () => time);
  assert.equal(await copies.want("a"), "none");
  time += 30_000;
  assert.equal(await copies.want("a"), "none");
  assert.equal(asked, 1);
  time += 60_000;
  await copies.want("a");
  assert.equal(asked, 2);
});
