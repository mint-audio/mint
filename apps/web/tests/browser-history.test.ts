import assert from "node:assert/strict";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { BrowserListeningHistory } from "../src/browser/history";
import { deleteHistory, fetchHistory, fetchHistoryPreferences, listenBrainzAccount, setHistoryPrivateSession } from "../src/browser/history-api";
import { HistoryState } from "../src/browser/history-state";

const id = "00000000-0000-4000-8000-000000000001";
const trackId = "00000000-0000-4000-8000-000000000002";
const row = (n = 1) => ({
  event: { id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`, trackId, userId: id,
    createdAt: "2026-01-01T00:00:00Z", listenedMs: 2000, completed: false },
  track: { id: trackId, title: "Test song", artist: "Test artist", album: null, year: null, durationSec: 90,
    stage: "ready", progress: 1, detail: null, source: null, artworkUrl: "", youtubeVideoId: null,
    updatedAt: "2026-01-01T00:00:00Z" },
});
const page = (entries: unknown[]) => Response.json({ entries });
const preferences = (privateSession = false) => Response.json({ privateSession, likes: [], exclusions: [] });
const ok = () => Response.json({ ok: true });

function transport(responses: (Response | Promise<Response>)[]) {
  const calls: { url: string; init?: RequestInit }[] = [];
  const fetcher: typeof fetch = async (input, init) => {
    calls.push({ url: String(input), init });
    const response = responses.shift();
    assert.ok(response, "unexpected fetch");
    return response;
  };
  return { calls, fetcher };
}

test("Rust history requests use cookie-only same-origin transport and the documented shapes", async () => {
  const mock = transport([page([row()]), preferences(), preferences(true), ok(), ok()]);
  assert.equal((await fetchHistory(2, mock.fetcher))[0]?.event.id, id);
  assert.equal(await fetchHistoryPreferences(mock.fetcher), false);
  await setHistoryPrivateSession(true, mock.fetcher);
  await deleteHistory(id, mock.fetcher);
  await deleteHistory(null, mock.fetcher);
  assert.deepEqual(mock.calls.map(({ url, init }) => [url, init?.method]), [
    ["/api/music/history?page=2", "GET"], ["/api/music/preferences", "GET"],
    ["/api/music/preferences", "PATCH"], [`/api/music/history/${id}`, "DELETE"],
    ["/api/music/history", "DELETE"],
  ]);
  for (const { init } of mock.calls) {
    assert.equal(init?.credentials, "same-origin");
    assert.equal(init?.mode, "cors");
    assert.equal(init?.cache, "no-store");
    assert.equal(init?.redirect, "error");
  }
  assert.deepEqual(JSON.parse(String(mock.calls[2]?.init?.body)), { privateSession: true });
  assert.equal(mock.calls[3]?.init?.body, undefined);
});

test("rejects malformed or unconfirmed responses and invalid IDs and pages", async () => {
  await assert.rejects(fetchHistory(10001, transport([]).fetcher), /Invalid history page/);
  await assert.rejects(deleteHistory("../history", transport([]).fetcher), /Invalid play ID/);
  await assert.rejects(fetchHistory(0, transport([page([row(), row()])]).fetcher), /invalid response/);
  await assert.rejects(fetchHistory(0, transport([page([{ ...row(), event: { ...row().event, trackId: id } }])]).fetcher), /invalid response/);
  await assert.rejects(setHistoryPrivateSession(true, transport([preferences(false)]).fetcher), /could not be confirmed/);
  await assert.rejects(deleteHistory(null, transport([Response.json({})]).fetcher), /could not be confirmed/);
  await assert.rejects(fetchHistory(0, transport([Response.json({ error: "Sign in again." }, { status: 401 })]).fetcher), /Sign in again/);
});

test("paginates 101-item sentinel and ignores stale loads and disposal", async () => {
  let resolve!: (value: Response) => void;
  const delayed = new Promise<Response>((done) => { resolve = done; });
  const mock = transport([delayed, preferences(), page(Array.from({ length: 101 }, (_, index) => row(index + 1))), preferences(true)]);
  const updates: number[] = [];
  const store = new HistoryState((state) => updates.push(state.page), () => {}, mock.fetcher);
  const old = store.load(0);
  await store.load(1);
  resolve(page([]));
  await old;
  assert.equal(store.state.page, 1);
  assert.equal(store.state.entries?.length, 101);
  assert.equal(store.state.privateSession, true);
  const before = updates.length;
  store.dispose();
  await store.load();
  assert.equal(updates.length, before);
});

test("deletion serializes writes, resets the current play and refills the current page", async () => {
  let resolve!: (value: Response) => void;
  const delayed = new Promise<Response>((done) => { resolve = done; });
  const mock = transport([page([row()]), preferences(), delayed, page([row(2)]), preferences()]);
  let resets = 0;
  const store = new HistoryState(() => {}, () => { resets++; }, mock.fetcher);
  await store.load();
  const deleting = store.change({ kind: "delete", eventIds: [id] });
  await store.change({ kind: "delete", eventIds: null });
  await store.load(1);
  assert.equal(mock.calls.length, 3);
  resolve(ok());
  await deleting;
  assert.equal(resets, 2);
  assert.equal(store.state.entries?.[0]?.event.id, row(2).event.id);
  assert.equal(store.state.notice, "Removed from your history.");
});

test("a repeated song is removed with all its plays, stops at a failure and shows what is left", async () => {
  const mock = transport([page([row(1), row(2), row(3)]), preferences(), ok(), Response.json({ error: "Busy" }, { status: 503 }), page([row(2), row(3)]), preferences()]);
  const store = new HistoryState(() => {}, () => {}, mock.fetcher);
  await store.load();
  const ids = [1, 2, 3].map((n) => row(n).event.id);
  await store.change({ kind: "delete", eventIds: [...ids, trackId.replace("2", "9")] });
  assert.equal(mock.calls.length, 2);
  await store.change({ kind: "delete", eventIds: ids });
  assert.deepEqual(mock.calls.slice(2, 4).map(({ url }) => url), ids.slice(0, 2).map((event) => `/api/music/history/${event}`));
  assert.equal(store.state.entries?.length, 2);
  assert.match(store.state.error, /Busy/);
});

test("empty later page after deletion returns to first page, while clear targets all pages", async () => {
  const mock = transport([page([row()]), preferences(), ok(), page([]), preferences(), page([row(2)]),
    ok(), page([]), preferences()]);
  const store = new HistoryState(() => {}, () => {}, mock.fetcher);
  await store.load(1);
  await store.change({ kind: "delete", eventIds: [id] });
  assert.equal(store.state.page, 0);
  assert.equal(store.state.entries?.[0]?.event.id, row(2).event.id);
  await store.change({ kind: "delete", eventIds: null });
  assert.equal(mock.calls[6]?.url, "/api/music/history");
  assert.deepEqual(store.state.entries, []);
});

test("uncertain private-session writes reset history and refresh authoritative preferences", async () => {
  const mock = transport([page([row()]), preferences(), Response.json({ error: "Unavailable" }, { status: 503 }),
    page([row()]), preferences(true)]);
  let resets = 0;
  const store = new HistoryState(() => {}, () => { resets++; }, mock.fetcher);
  await store.load();
  await store.change({ kind: "private", value: true });
  assert.equal(resets, 2);
  assert.equal(store.state.privateSession, true);
  assert.match(store.state.error, /may have been applied/);
  assert.equal(store.state.notice, "");
});

test("ending a private session resets the play and uses the refreshed preference", async () => {
  const mock = transport([page([]), preferences(true), preferences(false), page([]), preferences(false)]);
  let resets = 0;
  const store = new HistoryState(() => {}, () => { resets++; }, mock.fetcher);
  await store.load();
  await store.change({ kind: "private", value: false });
  assert.equal(store.state.privateSession, false);
  assert.equal(store.state.notice, "Listening history is recording again.");
  assert.equal(resets, 2);
  assert.deepEqual(JSON.parse(String(mock.calls[2]?.init?.body)), { privateSession: false });
});

test("failed refresh hides stale history and retry restores it", async () => {
  const mock = transport([page([row()]), preferences(), ok(), Response.json({ error: "Sign in again." }, { status: 401 }),
    preferences(), page([]), preferences()]);
  const store = new HistoryState(() => {}, () => {}, mock.fetcher);
  await store.load();
  await store.change({ kind: "delete", eventIds: [id] });
  assert.equal(store.state.entries, null);
  assert.match(store.state.error, /Change confirmed.*Sign in again/);
  await store.load();
  assert.deepEqual(store.state.entries, []);
  assert.equal(store.state.error, "");
});

test("initial page exposes loading instead of a misleading empty or destructive state", () => {
  const html = renderToStaticMarkup(createElement(BrowserListeningHistory));
  assert.match(html, /Loading listening history/);
  assert.doesNotMatch(html.split("<dialog")[0]!, /A fresh start|Delete all history|Start private session/);
});

test("ListenBrainz connects, disconnects, and passes on why a token was refused", async () => {
  const account = (username: string | null) => Response.json({ username, refused: false });
  const refusal = Response.json({ error: "ListenBrainz doesn’t know that token. Copy it again." }, { status: 400 });
  const mock = transport([account(null), account("ada"), account(null), refusal, account(null)]);
  assert.equal((await listenBrainzAccount(undefined, mock.fetcher)).username, null);
  assert.equal((await listenBrainzAccount("example", mock.fetcher)).username, "ada");
  assert.equal((await listenBrainzAccount(null, mock.fetcher)).username, null);
  await assert.rejects(listenBrainzAccount("old", mock.fetcher), /doesn’t know that token/);
  await assert.rejects(listenBrainzAccount("example", mock.fetcher), /invalid response/);
  assert.deepEqual(mock.calls.map(({ init }) => [init?.method, init?.body]).slice(0, 3),
    [["GET", undefined], ["PUT", '{"token":"example"}'], ["DELETE", undefined]]);
});
