import assert from "node:assert/strict";
import test from "node:test";
import * as React from "react";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ListeningHeader, ListeningSidebarBrand, MobileNav, PendingRequestsCounter, SettingsLink, SidebarNav } from "../src/components/app/sidebar-nav";
import { RealtimeProvider } from "../src/components/realtime";

type Snapshot = { count: number | null; error: boolean };
const json = (body: unknown, status = 200) => Response.json(body, { status });
const deferred = () => {
  let resolve!: (response: Response) => void;
  const promise = new Promise<Response>((done) => { resolve = done; });
  return { promise, resolve };
};
const render = (path: string, child: React.ReactNode) => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { value: { location: new URL(path, "https://mint.invalid") }, configurable: true });
  try {
    return renderToStaticMarkup(createElement(RealtimeProvider, { enabled: false, children: child }));
  } finally {
    if (previous) Object.defineProperty(globalThis, "window", previous);
    else Reflect.deleteProperty(globalThis, "window");
  }
};

test("admin count uses the bounded same-origin cookie endpoint", async () => {
  const results: Snapshot[] = [];
  let seen: { url: string; init?: RequestInit } | undefined;
  const counter = new PendingRequestsCounter(true, (result) => results.push(result), async (input, init) => {
    seen = { url: String(input), init };
    return json({ users: [], nextCursor: null, pending: 7 });
  });
  await counter.load();
  assert.equal(seen?.url, "/api/admin/accounts?status=pending&limit=1");
  assert.equal(seen?.init?.credentials, "same-origin");
  assert.equal(seen?.init?.mode, "cors");
  assert.equal(seen?.init?.cache, "no-store");
  assert.equal(seen?.init?.redirect, "error");
  assert.equal(seen?.init?.method, undefined);
  assert.deepEqual(results, [{ count: 7, error: false }]);
});

test("non-admins never fetch or accept realtime pending counts", async () => {
  const results: Snapshot[] = [];
  const counter = new PendingRequestsCounter(false, (result) => results.push(result), async () => {
    assert.fail("non-admin must not fetch account data");
  });
  await counter.load();
  counter.receive(4);
  assert.deepEqual(results, []);
});

test("newer realtime counts win over slow success and failure, including zero", async () => {
  for (const response of [json({ pending: 8 }), json({ error: "unavailable" }, 503)]) {
    const request = deferred();
    const results: Snapshot[] = [];
    const counter = new PendingRequestsCounter(true, (result) => results.push(result), () => request.promise);
    const loading = counter.load();
    counter.receive(3);
    counter.receive(0);
    request.resolve(response);
    await loading;
    assert.deepEqual(results, [{ count: 3, error: false }, { count: 0, error: false }]);
  }
});

test("failed, malformed and stale responses cannot be presented as an empty count", async () => {
  for (const response of [
    json({ error: "Sign in again." }, 401),
    new Response("<html>", { headers: { "content-type": "text/html" } }),
    json({ pending: -1 }), json({ pending: 2.5 }), json({ pending: "1" }), json({}),
  ]) {
    const results: Snapshot[] = [];
    const counter = new PendingRequestsCounter(true, (result) => results.push(result), async () => response);
    await counter.load();
    assert.deepEqual(results, [{ count: null, error: true }]);
    counter.receive(2);
    assert.deepEqual(results.at(-1), { count: 2, error: false });
  }

  const old = deferred();
  const fresh = deferred();
  const responses = [old.promise, fresh.promise];
  const results: Snapshot[] = [];
  const counter = new PendingRequestsCounter(true, (result) => results.push(result), () => responses.shift()!);
  const first = counter.load();
  const second = counter.load();
  fresh.resolve(json({ pending: 5 }));
  await second;
  old.resolve(json({ pending: 9 }));
  await first;
  assert.deepEqual(results, [{ count: 5, error: false }]);
});

test("invalid events do not invalidate a valid response; disposal suppresses late results", async () => {
  const request = deferred();
  const results: Snapshot[] = [];
  const counter = new PendingRequestsCounter(true, (result) => results.push(result), () => request.promise);
  const loading = counter.load();
  for (const value of [-1, 1.5, "2", null, Infinity]) counter.receive(value);
  request.resolve(json({ pending: 1 }));
  await loading;
  assert.deepEqual(results, [{ count: 1, error: false }]);

  const later = deferred();
  const afterDisposal: Snapshot[] = [];
  const disposed = new PendingRequestsCounter(true, (result) => afterDisposal.push(result), () => later.promise);
  const pending = disposed.load();
  disposed.dispose();
  disposed.receive(4);
  later.resolve(json({ pending: 3 }));
  await pending;
  assert.deepEqual(afterDisposal, []);
});

test("controlled count appears in desktop navigation and mobile settings accessibility", () => {
  const sidebar = render("/app", createElement(SidebarNav, {
    isAdmin: true, pendingRequests: 0, controlledPendingRequests: 4, playlistsAvailable: false,
  }));
  assert.match(sidebar, /aria-label="Admin portal \(4 pending\)"/);
  const admin = render("/app/manage", createElement(SidebarNav, {
    isAdmin: true, pendingRequests: 0, controlledPendingRequests: 4, playlistsAvailable: false,
  }));
  assert.match(admin, /aria-label="Members \(4 pending\)"/);
  const legacy = render("/app", createElement(SidebarNav, {
    isAdmin: true, pendingRequests: 2, playlistsAvailable: false,
  }));
  assert.match(legacy, /aria-label="Admin portal \(2 pending\)"/);
  const member = render("/app", createElement(SidebarNav, {
    isAdmin: false, pendingRequests: 0, controlledPendingRequests: 4, playlistsAvailable: false,
  }));
  assert.doesNotMatch(member, /Admin portal|4 pending/);
  const mobile = render("/app", createElement(SettingsLink, { name: "Example", pendingRequests: 4 }));
  assert.match(mobile, /aria-label="Settings \(4 pending in Admin portal\)"/);
  assert.match(mobile, /md:hidden[^"]*"[^>]*>4</);
});

test("listening branding belongs only to the scrolling Home page", () => {
  assert.match(render("/app/", createElement(ListeningHeader, { home: true })), /<header class="listening-home-header">[\s\S]*Mint/);
  for (const path of ["/app/search", "/app/artist/UCdemo", "/app/album/MPREdemo", "/app/settings", "/app/now-playing"]) {
    assert.equal(render(path, createElement(ListeningHeader, { home: true })), "");
    assert.equal(render(path, createElement(ListeningHeader, { isAdmin: true })), "");
    assert.equal(render(path, createElement(ListeningSidebarBrand, { isAdmin: true })), "");
  }
  assert.equal(render("/app", createElement(ListeningSidebarBrand, { isAdmin: true })), "");
});

test("admin branding and header controls retain their existing workspace", () => {
  assert.match(render("/app/manage", createElement(ListeningSidebarBrand, { isAdmin: true })), /Mint/);
  assert.match(render("/app/manage", createElement(ListeningHeader, { isAdmin: true }, createElement(SettingsLink, { name: "Demo" }))), /listening-topbar[\s\S]*aria-label="Settings"/);
  assert.equal(render("/app/manage", createElement(ListeningHeader, { isAdmin: false })), "");
});

test("account settings stay accessible in navigation without the listening header", () => {
  for (const path of ["/app", "/app/search", "/app/settings"]) {
    const desktop = render(path, createElement(SidebarNav, { isAdmin: true, pendingRequests: 4, playlistsAvailable: false, accountName: "Demo" }));
    const mobile = render(path, createElement(MobileNav, { isAdmin: true, pendingRequests: 4, accountName: "Demo" }));
    for (const html of [desktop, mobile]) {
      assert.match(html, /<a(?=[^>]*href="\/app\/settings")(?=[^>]*aria-label="Settings \(4 pending in Admin portal\)")[^>]*>/);
      if (path === "/app/settings") assert.match(html, /aria-label="Settings[^"]*" aria-current="page"/);
    }
    assert.match(desktop, /aria-label="Admin portal \(4 pending\)"/);
  }
});
