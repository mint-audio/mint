import assert from "node:assert/strict";
import { test } from "node:test";
import { linkAccess, memberAccess, playlistCode, playlistJoinPath, queueTitle, saveAsPlaylist } from "../src/playlists.ts";

const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;

test("a share link is read from a message, a link or its code", () => {
  const code = "ABCDEFGH2345";
  for (const text of [`Listen: https://mint.test${playlistJoinPath(code)} !`, code.toLowerCase(), ` ${code} `]) assert.equal(playlistCode(text), code);
  for (const text of ["", "hello", "https://mint.test/app/blend/ABCDEFGH", "https://mint.test/app/collection/x"]) assert.equal(playlistCode(text), null);
  assert.deepEqual([null, { code, canEdit: false }, { code, canEdit: true }].map(linkAccess), ["off", "listen", "edit"]);
  assert.deepEqual([{}, { canEdit: false }, { accepted: false, canEdit: true }].map(memberAccess), ["Can edit", "Can listen", "Invited"]);
});

test("a long queue is saved in order and in parts, without songs that are not in Mint", async () => {
  const sent: { path: string; method: string; body: { trackIds?: string[]; revision?: number } }[] = [];
  const send = async (path: string, method: string, body: object) => { sent.push({ path, method, body }); return { id: "p", revision: sent.length } as never; };
  const ids = Array.from({ length: 2300 }, (_, n) => id(n));
  assert.deepEqual(await saveAsPlaylist(send, "Mix", ["yt:abc", ...ids]), { id: "p", title: "Mix" });
  assert.deepEqual(sent.map(({ path, method, body }) => [path, method, body.revision, body.trackIds!.length]),
    [["collections", "POST", undefined, 1000], ["collections/p", "PATCH", 1, 1000], ["collections/p", "PATCH", 2, 300]]);
  assert.deepEqual(sent.flatMap(({ body }) => body.trackIds), ids);
  await assert.rejects(saveAsPlaylist(send, "Mix", ["yt:abc"]), /aren’t in Mint/);
});

test("songs that are gone are skipped, and a failed save leaves nothing behind", async () => {
  const bodies: Record<string, unknown>[] = [];
  await saveAsPlaylist(async (_path, _method, body) => {
    bodies.push(body as never);
    if (!("skipMissing" in body)) throw new Error("One or more songs no longer exist. Reload and try again.");
    return { id: "p", revision: 1 } as never;
  }, "Mix", [id(1)]);
  assert.equal(bodies.length, 2);
  const actions: unknown[] = [];
  await assert.rejects(saveAsPlaylist(async (_path, _method, body) => {
    const action = (body as { action?: string }).action;
    actions.push(action);
    if (action === "append") throw new Error("offline");
    return { id: "p", revision: 1 } as never;
  }, "Mix", Array.from({ length: 1001 }, (_, n) => id(n))), /offline/);
  assert.deepEqual(actions, [undefined, "append", "delete"]);
});

test("a saved queue is named after the day", () => {
  assert.match(queueTitle(undefined, new Date(2026, 11, 15)), /^My queue · .*15/);
  assert.match(queueTitle("Ada’s Jam", new Date(2026, 11, 15)), /^Ada’s Jam · /);
});
