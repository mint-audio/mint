import assert from "node:assert/strict";
import test from "node:test";
import { describedArtist } from "../src/lib/described-artist";

const id = "7b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c";
const answer = (body: unknown, ok = true) => (async () => ({ ok, json: async () => body })) as unknown as typeof fetch;

test("a saved song that is linked goes to the artist of the song that describes it", async () => {
  let asked = 0;
  const fetcher = (async (url: string) => { asked++; assert.equal(url, `/api/player/info/${id}`); return { ok: true, json: async () => ({ track: { described: { id: "abcdefghijk", artistIds: ["UCpaperlanterns000000000"], name: "Music" } } }) }; }) as unknown as typeof fetch;
  assert.equal(await describedArtist(id, fetcher), "UCpaperlanterns000000000");
  assert.equal(await describedArtist(id, fetcher), "UCpaperlanterns000000000");
  assert.equal(asked, 1, "asked once per song");
});

test("other songs have none, and a failed question is asked again", async () => {
  assert.equal(await describedArtist("yt:abcdefghijk", answer({})), null);
  assert.equal(await describedArtist("1b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c", answer({ track: { described: null } })), null, "not linked");
  const other = "0b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c";
  assert.equal(await describedArtist(other, answer(null, false)), null);
  assert.equal(await describedArtist(other, answer({ track: { described: { id: "x", artistIds: ["UCpaperlanterns000000000"] } } })), "UCpaperlanterns000000000");
});
