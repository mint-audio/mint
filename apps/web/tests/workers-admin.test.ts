import assert from "node:assert/strict";
import test from "node:test";
import { normalizeOverview } from "../src/browser/workers-admin-api";
import { defaultWorkerName, detectPlatform, formatBytes, isNewerVersion, phaseLabel, progressPercent, relativeTime, workerStatus } from "../src/browser/workers-admin-state";

test("formatters", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1536), "1.5 KB");
  assert.equal(formatBytes(5 * 1024 ** 3), "5.0 GB");
  const now = Date.parse("2026-01-01T00:10:00Z");
  assert.equal(relativeTime(null, now), "never");
  assert.equal(relativeTime("2026-01-01T00:09:30Z", now), "30s ago");
  assert.equal(relativeTime("2025-12-30T00:10:00Z", now), "2d ago");
  assert.equal(progressPercent(0.5), 50);
  assert.equal(progressPercent(null), null);
  assert.equal(phaseLabel("uploading", "acquisition"), "Uploading");
  assert.equal(phaseLabel("", "analysis"), "Analyzing");
});

test("versions, names, platform and status", () => {
  assert.ok(isNewerVersion("0.10.0", "0.9.2"));
  assert.ok(!isNewerVersion("1.0.0", "v1.0.0"));
  assert.ok(!isNewerVersion(null, "1.0.0"));
  assert.equal(defaultWorkerName([]), "Volunteer 1");
  assert.equal(defaultWorkerName(["Volunteer 2"]), "Volunteer 3");
  assert.equal(detectPlatform("Mozilla/5.0 (Windows NT 10.0)"), "windows");
  assert.equal(detectPlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X)"), "mac");
  assert.equal(detectPlatform("Mozilla/5.0 (X11; Linux x86_64)"), "linux");
  assert.equal(workerStatus({ status: "active", online: false, lastSeenAt: null }), "waiting");
  assert.equal(workerStatus({ status: "disabled", online: true, lastSeenAt: null }), "disabled");
});

test("overview normalisation tolerates sparse responses", () => {
  const o = normalizeOverview({ workers: [{ id: "a", name: "W", online: true, kinds: { analysis: false }, current: [{ jobId: "j", progress: 0.2 }] }] });
  assert.equal(o.workers[0]!.kinds.acquisition, true);
  assert.equal(o.workers[0]!.kinds.analysis, false);
  assert.equal(o.workers[0]!.current[0]!.title, "Untitled");
  assert.equal(o.summary.total, 1);
  assert.equal(o.latestWorkerVersion, null);
});
