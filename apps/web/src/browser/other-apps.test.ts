import assert from "node:assert/strict";
import test from "node:test";
import { otherApps } from "./other-apps";

test("other apps are listed, added and removed, and say why not", async () => {
  const calls: string[] = [];
  const answer = { enabled: true, username: "ada@example.invalid", password: null, apps: [{ id: "a", name: "Car", lastUsedAt: null }] };
  const fetcher = (async (path: string, init: RequestInit) => {
    calls.push(`${init.method} ${path} ${init.body ?? ""}`.trim());
    return init.method === "POST" ? Response.json({ error: "Remove an app before adding another." }, { status: 409 }) : Response.json(answer);
  }) as typeof fetch;
  assert.deepEqual(await otherApps(undefined, fetcher), answer);
  await otherApps({ remove: "a/b" }, fetcher);
  await assert.rejects(otherApps({ name: "Car" }, fetcher), /Remove an app/);
  assert.deepEqual(calls, ["GET /api/music/other-apps", "DELETE /api/music/other-apps/a%2Fb", 'POST /api/music/other-apps {"name":"Car"}']);
  await assert.rejects(otherApps(undefined, async () => { throw new TypeError("failed"); }), /reach Mint/);
});
