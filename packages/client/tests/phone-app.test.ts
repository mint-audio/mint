import assert from "node:assert/strict";
import { test } from "node:test";
import { newerBuild } from "../src/phone-app";

const server = (build: number) => ({ android: { version: "1.0.0", build, bytes: 1 } });

test("only a newer build is offered, and only to an app that knows its own", () => {
  assert.equal(newerBuild("29900000", server(29900001)), 29900001);
  assert.equal(newerBuild("29900000", server(29900000)), null);
  assert.equal(newerBuild("29900001", server(29900000)), null);
  assert.equal(newerBuild(undefined, server(29900000)), null);
  assert.equal(newerBuild(5, { ...server(9), windows: { version: "1.0.0", build: 6, bytes: 1 } }, "windows"), 6);
  assert.equal(newerBuild(5, server(9), "windows"), null);
  for (const answer of [undefined, {}, { android: null }, { android: { build: "new" } }]) assert.equal(newerBuild("1", answer), null);
});
