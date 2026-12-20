import assert from "node:assert/strict";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { BrowserAcquisitionAdmin } from "../src/browser/acquisition-admin";
import { fetchAcquisitionJobs, retryAcquisitionJob } from "../src/browser/acquisition-admin-api";
import { AcquisitionAdminState } from "../src/browser/acquisition-admin-state";
import { browserRoute } from "../src/browser/routes";

const id = "00000000-0000-4000-8000-000000000001";
const item = { trackId: id, title: "Track", artist: "Artist", state: "failed" as const, attempts: 2,
  updatedAt: "2026-01-01T00:00:00.123456Z", retryAllowed: true };
const json = (body: unknown, status = 200) => Response.json(body, { status });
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
function deferred() {
  let resolve!: (response: Response) => void;
  return { promise: new Promise<Response>((done) => { resolve = done; }), resolve: (value: Response) => resolve(value) };
}

test("jobs route and role guard leave unsupported worker routes unavailable", () => {
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=jobs"), true), { kind: "admin-jobs" });
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=workers"), true), { kind: "admin-workers" });
  const user = { id, name: "Example", email: "example@example.test", role: "user" as const, status: "active" as const };
  assert.match(renderToStaticMarkup(createElement(BrowserAcquisitionAdmin, { user })), /administrator account is required/);
});

test("uses Rust endpoints and preserves exact retry version and private transport", async () => {
  const mock = transport([json({ jobs: [item], nextCursor: null }), json({ queued: true })]);
  const page = await fetchAcquisitionJobs("failed", `${item.updatedAt}|${id}`, mock.fetcher);
  await retryAcquisitionJob(page.jobs[0]!, mock.fetcher);
  assert.equal(mock.calls[0]?.url, `/api/admin/acquisition-jobs?state=failed&cursor=${encodeURIComponent(`${item.updatedAt}|${id}`)}`);
  assert.equal(mock.calls[1]?.url, `/api/admin/acquisition-jobs/${id}/retry`);
  assert.deepEqual(JSON.parse(String(mock.calls[1]?.init?.body)), { updatedAt: item.updatedAt });
  for (const { init } of mock.calls) {
    assert.equal(init?.credentials, "same-origin"); assert.equal(init?.mode, "cors");
    assert.equal(init?.cache, "no-store"); assert.equal(init?.redirect, "error");
  }
});

test("rejects malformed or ineligible jobs and surfaces server errors", async () => {
  await assert.rejects(fetchAcquisitionJobs("all", null, transport([json({ jobs: [{}] })]).fetcher), /invalid response/);
  await assert.rejects(retryAcquisitionJob({ ...item, retryAllowed: false }, transport([]).fetcher), /cannot be retried/);
  await assert.rejects(retryAcquisitionJob(item, transport([json({ error: "Job changed." }, 409)]).fetcher), /Job changed/);
  await assert.rejects(retryAcquisitionJob(item, transport([json({ queued: false })]).fetcher), /could not be confirmed/);
});

test("retrying all failed jobs reports how many were queued and reloads", async () => {
  const mock = transport([json({ jobs: [{ ...item, reason: "Demo could not be reached.", retryAt: item.updatedAt }], nextCursor: null }),
    json({ queued: 12 }), json({ jobs: [], nextCursor: null }), json({ error: "Try later." }, 503), json({ jobs: [], nextCursor: null })]);
  const store = new AcquisitionAdminState(() => {}, mock.fetcher);
  await store.load("failed", [null]);
  assert.equal(store.state.data?.jobs[0]?.reason, "Demo could not be reached.");
  await store.retryFailed();
  assert.equal(mock.calls[1]?.url, "/api/admin/acquisition-jobs/retry-failed");
  assert.equal(mock.calls[1]?.init?.method, "POST");
  assert.equal(store.state.notice, "12 songs queued for retry.");
  await store.retryFailed();
  assert.match(store.state.error, /Try later/);
  assert.equal(store.state.notice, "");
});

test("latest filter wins over a delayed response", async () => {
  const older = deferred();
  const mock = transport([older.promise, json({ jobs: [], nextCursor: null })]);
  const store = new AcquisitionAdminState(() => {}, mock.fetcher);
  const first = store.load();
  await store.load("failed", [null]);
  older.resolve(json({ jobs: [item], nextCursor: null }));
  await first;
  assert.equal(store.state.filter, "failed");
  assert.deepEqual(store.state.data?.jobs, []);
});

test("uncertain retries serialize and refresh authoritative state", async () => {
  const pending = deferred();
  const mock = transport([json({ jobs: [item], nextCursor: null }), pending.promise,
    json({ jobs: [{ ...item, state: "queued", retryAllowed: false }], nextCursor: null })]);
  const store = new AcquisitionAdminState(() => {}, mock.fetcher);
  await store.load();
  const retry = store.retry(store.state.data!.jobs[0]!);
  await store.load("running", [null]);
  assert.equal(mock.calls.length, 2);
  pending.resolve(json({ error: "Conflict" }, 409));
  await retry;
  assert.equal(store.state.data?.jobs[0]?.state, "queued");
  assert.match(store.state.error, /Conflict.*may have been applied/);
  assert.equal(store.state.notice, "");
});
