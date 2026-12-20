import assert from "node:assert/strict";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { BrowserAnalysisAdmin } from "../src/browser/analysis-admin";
import { changeAnalysis, fetchAnalysisDiagnostics } from "../src/browser/analysis-admin-api";
import { AnalysisAdminState } from "../src/browser/analysis-admin-state";
import { browserRoute } from "../src/browser/routes";

const id = "00000000-0000-4000-8000-000000000001";
const controls = { enabled: true, paused: false, executionMode: "hybrid" as const, concurrency: 1,
  maxDurationSec: 3600, timeoutSec: 300, intervalSec: 30, startHourUtc: 0, endHourUtc: 24 };
const data = (override = {}) => ({ version: 2, total: 3, covered: 1, v1Covered: 1, v2Covered: 0, statuses: { failed: 1 },
  controls, workers: [], recent: [], backfill: null, notes: [], ...override });
const backfill = { mode: "missing", status: "queuing", total: 3, scanned: 0, queued: 0 };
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

test("analysis route is available without turning unsupported admin tabs into fake pages", () => {
  assert.deepEqual(browserRoute("/app/manage", new URLSearchParams("tab=analysis"), true), { kind: "admin-analysis" });
  assert.deepEqual(browserRoute("/app/admin/analysis", new URLSearchParams(), true), { kind: "redirect", href: "/app/manage?tab=analysis" });
  for (const tab of ["matching", "catalog"]) {
    assert.deepEqual(browserRoute("/app/manage", new URLSearchParams(`tab=${tab}`), true), { kind: "unavailable", title: "Admin portal" });
  }
  const user = { id, name: "Example", email: "example@example.test", role: "user" as const, status: "active" as const };
  const html = renderToStaticMarkup(createElement(BrowserAnalysisAdmin, { user }));
  assert.match(html, /administrator account is required/);
  assert.doesNotMatch(html, /Analyze all/);
});

test("Rust analysis endpoints use cookie-only transport and exact payloads", async () => {
  const mock = transport([json(data()), json({ controls }), json({ backfill }, 202), json({ queued: 2, batchLimit: 500 }),
    json({ cancelled: 3 }), json({ queued: 1 }), json({ cancelled: 1 })]);
  assert.equal((await fetchAnalysisDiagnostics(mock.fetcher)).covered, 1);
  await changeAnalysis({ action: "settings", controls }, mock.fetcher);
  await changeAnalysis({ action: "process-all" }, mock.fetcher);
  await changeAnalysis({ action: "retry-failed" }, mock.fetcher);
  await changeAnalysis({ action: "cancel-all" }, mock.fetcher);
  await changeAnalysis({ action: "retry", trackId: id }, mock.fetcher);
  await changeAnalysis({ action: "cancel", trackId: id }, mock.fetcher);
  assert.deepEqual(mock.calls.map(({ url }) => url), [
    "/api/player/analysis", "/api/player/analysis", "/api/player/analysis", "/api/player/analysis",
    "/api/player/analysis", `/api/player/analysis/${id}`, `/api/player/analysis/${id}`,
  ]);
  assert.deepEqual(mock.calls.slice(1).map(({ init }) => JSON.parse(String(init?.body))), [
    { action: "settings", controls }, { action: "process-all" }, { action: "retry-failed" },
    { action: "cancel-all" }, { action: "retry" }, { action: "cancel" },
  ]);
  for (const { init } of mock.calls) {
    assert.equal(init?.credentials, "same-origin");
    assert.equal(init?.mode, "cors");
    assert.equal(init?.cache, "no-store");
    assert.equal(init?.redirect, "error");
  }
});

test("analysis errors, malformed successes and invalid inputs are not treated as success", async () => {
  await assert.rejects(fetchAnalysisDiagnostics(transport([json({ error: "Administrator access required" }, 403)]).fetcher), /Administrator access required/);
  await assert.rejects(fetchAnalysisDiagnostics(transport([json({ total: 0 })]).fetcher), /invalid response/);
  await assert.rejects(changeAnalysis({ action: "cancel-all" }, transport([new Response("<html>", { headers: { "content-type": "text/html" } })]).fetcher), /could not be confirmed/);
  await assert.rejects(changeAnalysis({ action: "upgrade-v1" }, transport([json({ backfill }, 202)]).fetcher), /could not be confirmed/);
  await assert.rejects(changeAnalysis({ action: "process-all" }, transport([json({ error: "A library scan is already queuing files." }, 409)]).fetcher), /already queuing/);
  await assert.rejects(changeAnalysis({ action: "retry", trackId: "../test" }, transport([]).fetcher), /Invalid track ID/);
  await assert.rejects(changeAnalysis({ action: "settings", controls: { ...controls, concurrency: 5 } }, transport([]).fetcher), /resource control/);
});

test("background refresh preserves edits and cannot overwrite a later mutation", async () => {
  const old = deferred();
  const mock = transport([json(data()), old.promise, json({ controls }), json(data({ controls: { ...controls, paused: true } }))]);
  const store = new AnalysisAdminState(() => {}, mock.fetcher);
  await store.load();
  store.edit({ ...controls, paused: true });
  const background = store.load(true);
  await store.change({ action: "settings", controls: { ...controls, paused: true } });
  old.resolve(json(data()));
  await background;
  assert.equal(store.state.controls?.paused, true);
  assert.equal(store.state.dirty, false);
  assert.equal(store.state.notice, "Resource controls saved.");
});

test("background refresh keeps unsaved controls, but shows server-enforced settings after save", async () => {
  const effective = { ...controls, executionMode: "remote-only" as const };
  const mock = transport([json(data()), json(data({ controls: effective })), json({ controls }), json(data({ controls: effective }))]);
  const store = new AnalysisAdminState(() => {}, mock.fetcher);
  await store.load();
  store.edit({ ...controls, concurrency: 3 });
  await store.load(true);
  assert.equal(store.state.controls?.concurrency, 3);
  assert.equal(store.state.controls?.executionMode, "hybrid");
  assert.equal(store.state.controlsChanged, true);
  await store.change({ action: "settings", controls: { ...controls, concurrency: 3 } });
  assert.equal(mock.calls.length, 2);
  store.useCurrentControls();
  store.edit({ ...controls, concurrency: 3 });
  await store.change({ action: "settings", controls: { ...controls, concurrency: 3 } });
  assert.deepEqual(store.state.controls, effective);
  assert.match(store.state.notice, /effective controls returned by the server/);
});

test("uncertain writes refresh authoritative controls and serialize changes", async () => {
  const writing = deferred();
  const updated = { ...controls, paused: true };
  const mock = transport([json(data()), writing.promise, json(data({ controls: updated }))]);
  const store = new AnalysisAdminState(() => {}, mock.fetcher);
  await store.load();
  store.edit(updated);
  const write = store.change({ action: "settings", controls: updated });
  await store.change({ action: "cancel-all" });
  await store.load();
  assert.equal(mock.calls.length, 2);
  writing.resolve(json({ error: "Unavailable" }, 503));
  await write;
  assert.equal(store.state.controls?.paused, true);
  assert.equal(store.state.dirty, false);
  assert.match(store.state.error, /may have been applied/);
  assert.equal(store.state.notice, "");
});

test("failed refresh hides stale data and retry restores effective controls", async () => {
  const effective = { ...controls, executionMode: "remote-only" as const };
  const mock = transport([json(data()), json({ controls }), json({ error: "Sign in again." }, 401), json(data({ controls: effective }))]);
  const store = new AnalysisAdminState(() => {}, mock.fetcher);
  await store.load();
  store.edit({ ...controls, paused: true });
  await store.change({ action: "settings", controls: { ...controls, paused: true } });
  assert.equal(store.state.data, null);
  assert.match(store.state.error, /Change confirmed.*Sign in again/);
  await store.load();
  assert.equal(store.state.controls?.executionMode, "remote-only");
  assert.equal(store.state.dirty, false);
});
