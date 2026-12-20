import assert from "node:assert/strict";
import { test } from "node:test";
import { browserRoute } from "./routes";

test("a member's page and the two lists around it have addresses of their own", () => {
  const id = "0f0e0d0c-0b0a-4908-8706-050403020100", at = (path: string) => browserRoute(path, new URLSearchParams());
  assert.deepEqual(at(`/app/people/${id.toUpperCase()}`), { kind: "member", id, around: undefined });
  assert.deepEqual(at(`/app/people/${id}/followers`), { kind: "member", id, around: "followers" });
  assert.equal(at(`/app/people/${id}/admin`).kind, "not-found");
  assert.deepEqual(at("/app/people"), { kind: "people" });
  assert.equal(at("/app/people/ada").kind, "not-found");
});
