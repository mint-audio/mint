import assert from "node:assert/strict";
import test from "node:test";
import { appLines, pluginLines, serverProblems, type Server } from "../src/browser/server-health";

const server: Server = { watched: true, parts: [], signIns: [], failedAt: null, update: null };

test("a healthy or older server has nothing to say", () => {
  assert.deepEqual(serverProblems({ server, backup: { lastAt: Date.now(), problem: null }, storage: null }), []);
  assert.deepEqual(serverProblems({}), []);
});

test("each problem is one plain line", () => {
  const hour = 3_600_000;
  const lines = serverProblems({
    server: { ...server, failedAt: Date.now() - 2 * hour, signIns: ["github", "something-new"],
      parts: [{ name: "redis", down: true, restarts: 0, lastAt: null }, { name: "mintd", down: false, restarts: 3, lastAt: Date.now() - hour }] },
    backup: { lastAt: Date.now() - 50 * hour, problem: "old" },
  });
  assert.equal(lines.length, 6);
  assert.match(lines[0]!, /^Live sync isn’t working/);
  assert.match(lines[1]!, /^Mint stopped and was restarted 3 times in the last day, most recently 1 h ago\./);
  assert.match(lines[2]!, /^The update 2 h ago didn’t work/);
  assert.deepEqual(lines.slice(4), ["The GitHub sign-in expired, so updates can’t be found. Run “mint login” on the server, then “mint update --check”.",
    "The something-new sign-in expired, so some songs can’t be added. Run “mint plugins login something-new” on the server."]);
});

test("an expired plugin sign-in says the plugin's name, once", () => {
  const lines = serverProblems({ server: { ...server, signIns: ["demo"], accounts: [{ id: "demo", name: "Demo" }] } });
  assert.deepEqual(lines, ["The Demo sign-in expired, so some songs can’t be added. Run “mint plugins login demo” on the server."]);
});

test("plugins go by their own names", () => {
  const part = { down: true, restarts: 0, lastAt: null };
  const lines = serverProblems({ server: { ...server, parts: [{ name: "demo", label: "Demo", ...part }, { name: "radio", ...part }] } });
  assert.match(lines[0]!, /^Demo isn’t working\. .*“mint logs demo”/);
  assert.match(lines[1]!, /^Radio isn’t working/);
});

test("a plugin that was undone is a problem, and a new version is one quiet line", () => {
  const note = { id: "radio", name: "Radio", version: "1.2", at: Date.now() - 2 * 3_600_000, why: "It stopped." };
  const seen: Server = { ...server, plugins: [{ ...note, what: "failed" }, { ...note, what: "update", why: "" }, { ...note, what: "source", name: "Ada’s plugins" }, { ...note, what: "unusable", at: null }] };
  assert.deepEqual(serverProblems({ server: seen }), [
    "The update of the plugin Radio to 1.2 2 h ago didn’t work, so the version before stays in use: It stopped. Run “mint plugins update radio” on the server to try again.",
    "Ada’s plugins, where plugins come from, hasn’t worked for over a week: It stopped. Run “mint source” on the server.",
    "The installed plugin Radio isn’t used: It stopped.",
  ]);
  assert.deepEqual(pluginLines(seen), ["Plugin Radio: version 1.2 is there. Run “mint plugins update radio” on the server."]);
  assert.deepEqual(pluginLines({ ...server, plugins: [{ ...note, what: "update", why: "Use much more memory. Install it yourself: mint plugins install radio" }] }),
    ["Plugin Radio: version 1.2 is there. It wants more than before: Use much more memory. Install it yourself: mint plugins install radio"]);
  assert.deepEqual(pluginLines(server), []);
});

test("a server nobody watches asks for the service once", () => {
  const lines = serverProblems({ server: { ...server, watched: false }, backup: { lastAt: null, problem: "never" } });
  assert.equal(lines.length, 1);
  assert.match(lines[0]!, /mint service install/);
});

test("an app that failed is a problem, and any other is one quiet line", () => {
  const at = Date.now() - 2 * 3_600_000, app = { name: "android", state: "current", version: "3.8.0", at, why: null } as const;
  const failed = { ...server, apps: [{ ...app, state: "failed" as const, why: "It closed right after opening." }, { ...app, name: "windows" }] };
  assert.deepEqual(serverProblems({ server: failed }),
    ["The Android app couldn’t be updated: It closed right after opening. Phones keep the version from 2 h ago. Run “mint apps build android” on the server to try again."]);
  assert.deepEqual(appLines(failed), ["Windows app 3.8.0 · updated 2 h ago"]);
  assert.match(serverProblems({ server: { ...server, apps: [{ ...app, state: "failed", version: null, at: null }] } })[0]!, /updated\. There is none to download yet\./);

  assert.deepEqual(appLines({ ...server, apps: [{ ...app, state: "building" }] }), ["Building the new Android app…"]);
  assert.deepEqual(appLines({ ...server, apps: [{ ...app, state: "waiting", version: null, at: null }] }), ["The Android app gets built soon"]);
  assert.deepEqual([appLines(server), appLines(null), serverProblems({ server })], [[], [], []]);
});
