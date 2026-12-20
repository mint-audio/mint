import assert from "node:assert/strict";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { BrowserAdminAccounts } from "./admin-accounts";
import { browserChangePassword } from "./auth-api";
import { cancelInvites, changeAdminAccount, createInvite, listAdminAccounts, resetAdminAccountPassword, type AccountFilter } from "./admin-accounts-api";
import { AdminAccountsState } from "./admin-accounts-state";

const id = "00000000-0000-4000-8000-000000000001";
const secondId = "00000000-0000-4000-8000-000000000002";
const account = (status: AccountFilter = "pending", accountId = id) => ({
  id: accountId, name: "Example", email: "example@example.test", role: "user", status,
  requestNote: null, createdAt: "2026-01-01T00:00:00Z", approvedAt: null, approvedBy: null,
});
const page = (users: unknown[], nextCursor: string | null = null) => Response.json({ users, nextCursor, pending: 1 });
const success = () => Response.json({ ok: true });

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

test("account API uses Rust paths, cookie-only same-origin transport and exact payloads", async () => {
  const mock = transport([page([account()], id), success(), success(), success(), success(), success(), success()]);
  assert.equal((await listAdminAccounts("pending", null, mock.fetcher)).nextCursor, id);
  await changeAdminAccount(id, { kind: "decision", approve: true }, mock.fetcher);
  await changeAdminAccount(id, { kind: "decision", approve: false }, mock.fetcher);
  await changeAdminAccount(id, { kind: "status", status: "disabled" }, mock.fetcher);
  await changeAdminAccount(id, { kind: "role", role: "admin" }, mock.fetcher);
  await changeAdminAccount(id, { kind: "delete" }, mock.fetcher);
  await changeAdminAccount(id, { kind: "clean", only: true }, mock.fetcher);
  assert.equal(mock.calls[0]?.url, "/api/admin/accounts?status=pending&limit=50");
  assert.deepEqual(mock.calls.slice(1).map((call) => [call.url, JSON.parse(String(call.init?.body))]), [
    [`/api/admin/accounts/${id}/decision`, { approve: true }],
    [`/api/admin/accounts/${id}/decision`, { approve: false }],
    [`/api/admin/accounts/${id}/status`, { status: "disabled" }],
    [`/api/admin/accounts/${id}/role`, { role: "admin" }],
    [`/api/admin/accounts/${id}/delete`, {}],
    [`/api/admin/accounts/${id}/clean`, { only: true }],
  ]);
  for (const { init } of mock.calls) {
    assert.equal(init?.credentials, "same-origin");
    assert.equal(init?.mode, "cors");
    assert.equal(init?.cache, "no-store");
    assert.equal(init?.redirect, "error");
  }
  assert.equal(mock.calls[1]?.init?.method, "POST");
  assert.deepEqual(mock.calls[1]?.init?.headers, { "content-type": "application/json" });
});

test("malformed success and server failures are never treated as success", async () => {
  await assert.rejects(listAdminAccounts("pending", null, transport([page([account("active")])]).fetcher), /invalid response/);
  await assert.rejects(listAdminAccounts("pending", null, transport([page([], id)]).fetcher), /invalid response/);
  await assert.rejects(changeAdminAccount(id, { kind: "status", status: "active" },
    transport([new Response("<html>", { headers: { "content-type": "text/html" } })]).fetcher), /could not be confirmed/);
  await assert.rejects(changeAdminAccount(id, { kind: "decision", approve: true },
    transport([Response.json({ error: "That account is not in the required state." }, { status: 409 })]).fetcher), /required state/);
  await assert.rejects(listAdminAccounts("active", null,
    transport([Response.json({ error: "Admin access required." }, { status: 403 })]).fetcher), /Admin access required/);
});

test("pagination preserves pages and retries failures from the start", async () => {
  const mock = transport([page([account("disabled")], id), page([account("disabled", secondId)]),
    Response.json({ error: "Sign in again." }, { status: 401 }), page([])]);
  const store = new AdminAccountsState(() => {}, mock.fetcher);
  await store.load("disabled");
  await store.load("disabled", true);
  assert.deepEqual(store.state.users?.map((row) => row.id), [id, secondId]);
  assert.equal(mock.calls[1]?.url, `/api/admin/accounts?status=disabled&limit=50&cursor=${id}`);
  await store.load();
  assert.equal(store.state.users, null);
  assert.match(store.state.error, /Sign in again/);
  await store.load();
  assert.deepEqual(store.state.users, []);
  assert.equal(store.state.error, "");
});

test("stale list responses cannot overwrite a newer filter or a disposed view", async () => {
  let resolveFirst!: (response: Response) => void;
  const first = new Promise<Response>((resolve) => { resolveFirst = resolve; });
  const mock = transport([first, page([account("active")])]);
  const store = new AdminAccountsState(() => {}, mock.fetcher);
  const old = store.load("pending");
  await store.load("active");
  resolveFirst(page([account()]));
  await old;
  assert.equal(store.state.filter, "active");
  assert.equal(store.state.users?.[0]?.status, "active");

  let resolveLast!: (response: Response) => void;
  let updates = 0;
  const last = new Promise<Response>((resolve) => { resolveLast = resolve; });
  const disposed = new AdminAccountsState(() => { updates++; }, transport([last]).fetcher);
  const loading = disposed.load();
  disposed.dispose();
  resolveLast(page([account()]));
  await loading;
  assert.equal(updates, 1);
});

test("mutations serialize and refresh even when the outcome is uncertain", async () => {
  let resolveWrite!: (response: Response) => void;
  const write = new Promise<Response>((resolve) => { resolveWrite = resolve; });
  const mock = transport([page([account()]), write, page([])]);
  const store = new AdminAccountsState(() => {}, mock.fetcher);
  await store.load();
  const changing = store.change(id, { kind: "decision", approve: true });
  await store.change(id, { kind: "decision", approve: false });
  await store.load("active");
  assert.equal(mock.calls.length, 2);
  resolveWrite(Response.json({ error: "Account service unavailable." }, { status: 503 }));
  await changing;
  assert.equal(mock.calls.length, 3);
  assert.deepEqual(store.state.users, []);
  assert.match(store.state.error, /may have been applied/);
  assert.match(store.state.error, /Account service unavailable/);
  assert.equal(store.state.notice, "");
});

test("confirmed mutation followed by failed refresh hides stale rows and permits retry", async () => {
  const mock = transport([page([account("active")]), success(),
    Response.json({ error: "Sign in again." }, { status: 401 }), page([])]);
  const store = new AdminAccountsState(() => {}, mock.fetcher);
  await store.load("active");
  await store.change(id, { kind: "status", status: "disabled" });
  assert.equal(store.state.users, null);
  assert.match(store.state.error, /Account change confirmed.*Sign in again/);
  await store.load();
  assert.deepEqual(store.state.users, []);
});

test("successful restore refreshes the current filter and reports confirmed completion", async () => {
  const mock = transport([page([account("disabled")]), success(), page([])]);
  const store = new AdminAccountsState(() => {}, mock.fetcher);
  await store.load("disabled");
  await store.change(id, { kind: "status", status: "active" });
  assert.equal(mock.calls[1]?.url, `/api/admin/accounts/${id}/status`);
  assert.deepEqual(JSON.parse(String(mock.calls[1]?.init?.body)), { status: "active" });
  assert.equal(mock.calls[2]?.url, "/api/admin/accounts?status=disabled&limit=50");
  assert.deepEqual(store.state.users, []);
  assert.equal(store.state.notice, "Account updated.");
  assert.equal(store.state.error, "");
});

test("a declined person can still be let in", async () => {
  const mock = transport([page([account("denied")]), success(), page([])]);
  const store = new AdminAccountsState(() => {}, mock.fetcher);
  await store.load("denied");
  assert.equal(store.state.users?.[0]?.status, "denied");
  await store.change(id, { kind: "status", status: "active" });
  assert.equal(mock.calls[0]?.url, "/api/admin/accounts?status=denied&limit=50");
  assert.equal(mock.calls[1]?.url, `/api/admin/accounts/${id}/status`);
  assert.deepEqual(JSON.parse(String(mock.calls[1]?.init?.body)), { status: "active" });
});

test("overlapping or repeated cursor pages are rejected rather than displayed", async () => {
  const store = new AdminAccountsState(() => {}, transport([page([account()], id), page([account()])]).fetcher);
  await store.load();
  await store.load("pending", true);
  assert.equal(store.state.users, null);
  assert.match(store.state.error, /Reload it to continue/);
});

test("password reset returns the one-time password and never accepts an unconfirmed reply", async () => {
  const mock = transport([Response.json({ password: "temporary23456789" }), success(),
    Response.json({ error: "Admin access required." }, { status: 403 })]);
  assert.equal(await resetAdminAccountPassword(id, mock.fetcher), "temporary23456789");
  assert.equal(mock.calls[0]?.url, `/api/admin/accounts/${id}/reset-password`);
  assert.equal(mock.calls[0]?.init?.body, "{}");
  await assert.rejects(resetAdminAccountPassword(id, mock.fetcher), /could not be shown/);
  await assert.rejects(resetAdminAccountPassword(id, mock.fetcher), /Admin access required/);
});

test("an invite is only shown when the server really made one", async () => {
  const mock = transport([Response.json({ invite: "a".repeat(43) }), success()]);
  assert.equal(await createInvite(mock.fetcher), "a".repeat(43));
  await cancelInvites(mock.fetcher);
  assert.deepEqual(mock.calls.map((call) => [call.url, call.init?.method, call.init?.body]),
    [["/api/admin/invites", "POST", "{}"], ["/api/admin/invites/cancel", "POST", "{}"]]);
  await assert.rejects(createInvite(transport([success()]).fetcher), /could not be shown/);
  await assert.rejects(createInvite(transport([Response.json({ error: "Admin access required." }, { status: 403 })]).fetcher), /Admin access required/);
  await assert.rejects(cancelInvites(transport([Response.json({})]).fetcher), /could not be cancelled/);
});

test("changing a password reports success, field errors and unreadable replies apart", async () => {
  const data = { current: "old password", password: "a new password", confirm: "a new password" };
  const mock = transport([success(), Response.json({ fieldErrors: { current: "That isn't your current password." } }, { status: 400 }),
    new Response("<html>", { status: 502, headers: { "content-type": "text/html" } })]);
  assert.deepEqual(await browserChangePassword(data, mock.fetcher), { ok: true });
  assert.equal(mock.calls[0]?.url, "/api/browser-auth/password");
  assert.deepEqual(JSON.parse(String(mock.calls[0]?.init?.body)), data);
  assert.deepEqual(await browserChangePassword(data, mock.fetcher), { fieldErrors: { current: "That isn't your current password." } });
  assert.match((await browserChangePassword(data, mock.fetcher) as { error: string }).error, /could not be changed/);
});

test("component gates non-admin rendering without pretending client checks authorize requests", () => {
  const user = { id, name: "Example", email: "example@example.test", role: "user" as const, status: "active" as const };
  const markup = renderToStaticMarkup(createElement(BrowserAdminAccounts, { user }));
  assert.match(markup, /administrator account is required/);
  assert.doesNotMatch(markup, /Approve|Reject/);
});
