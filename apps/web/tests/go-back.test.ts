import assert from "node:assert/strict";
import test from "node:test";
import { goBack } from "../src/lib/go-back";

test("goBack returns to the previous page when history exists", () => {
  const calls: string[] = [];
  goBack(3, { push: (href) => calls.push(`push:${href}`) }, { back: () => calls.push("back") });
  assert.deepEqual(calls, ["back"]);
});

test("goBack falls back to the library without history", () => {
  const calls: string[] = [];
  goBack(1, { push: (href) => calls.push(`push:${href}`) }, { back: () => calls.push("back") });
  assert.deepEqual(calls, ["push:/app/library"]);
});
