import assert from "node:assert/strict";
import { test } from "node:test";
import * as React from "react";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { CHOOSING, HIGHEST, LOOKS, mySources, songChoice, sourceCompare, sourceSettings, sourceStats } from "@mint/client/choosing";
import { ToastProvider } from "@/components/ui/toast";
import { brings } from "./plugins-admin";
import { MySourcesSettings, WhyView } from "./song-sources";
import { CompareView, daysUntil, SourcesSettings, StatsView } from "./sources-admin";
import { WorkerPlugins, helped } from "./workers-admin";
import { normalizeWorker } from "./workers-admin-api";

function render(element: ReactElement) {
  const before = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try { return renderToStaticMarkup(createElement(ToastProvider, null, element)); }
  finally { if (before) Object.defineProperty(globalThis, "React", before); else Reflect.deleteProperty(globalThis, "React"); }
}
const sources = [{ id: "program:demo", name: "Demo" }, { id: "other", name: "Other" }];
const mine = (change: object = {}) => mySources({ mode: null, order: null, mayChoose: true, server: { mode: "fastest", highest: "cd" }, sources, ...change })!;
const admin = (change: object = {}) => sourceSettings({ mode: "balanced", membersChoose: true, lookMs: 2000, highest: "cd", sources: sources.map((source, index) => ({ ...source, on: !index, managed: "launcher" })), ...change })!;
const total = { songs: 3, asked: 10, had: 8, silent: 1, tried: 8, saved: 6, bytes: 10, startMs: 400, speed: 2e6, bitrate: 900, lossless: 1, overstated: 0.25 };

test("members see every way to choose, and the order only where it is theirs", () => {
  const html = render(createElement(MySourcesSettings, { mine: mine(), onChange: () => undefined }));
  for (const { title } of CHOOSING) assert.ok(html.includes(`>${title}<`), `${title} is missing from the web settings`);
  assert.ok(html.includes("Fastest for now") && html.includes("CD quality at most") && !html.includes("Move Demo"));
  assert.ok(render(createElement(MySourcesSettings, { mine: mine({ mode: "order" }), onChange: () => undefined })).includes("Move Demo"));
  const fixed = render(createElement(MySourcesSettings, { mine: mine({ mode: "order", mayChoose: false }), onChange: () => undefined }));
  assert.ok(fixed.includes("Fastest") && fixed.includes("Whoever runs this server decides") && !fixed.includes("radio") && !fixed.includes("Move Demo"));
});

test("administrators see every setting, and nothing to choose with one source", () => {
  const html = render(createElement(SourcesSettings, { settings: admin(), onChange: () => undefined }));
  for (const { detail } of CHOOSING.slice(0, 3)) assert.ok(html.includes(detail));
  for (const { title } of HIGHEST) assert.ok(html.includes(`>${title}<`));
  for (const { label } of LOOKS) assert.ok(html.includes(`>${label}<`));
  assert.ok(html.includes("Take songs from Other") && html.includes("Move Other") && html.includes("managed in the launcher"));
  const one = render(createElement(SourcesSettings, { settings: admin({ sources: [{ ...sources[0], on: true }] }), onChange: () => undefined }));
  assert.ok(!one.includes("How Mint chooses") && !one.includes("Move Demo") && one.includes("Highest quality to keep"));
});

test("a song says why its file was taken", () => {
  const choice = songChoice({ mode: "best", reason: "Demo had the best quality (lossless).", chosenAt: "2026-12-17T10:00:00Z", quality: { codec: "flac", lossless: true, sampleRate: 44100, bitDepth: 16 },
    offers: [{ source: "program:demo", name: "Demo", volunteer: true, answer: "yes", quality: { lossless: true }, startMs: 1200, taken: true }, { source: "other", name: "Other", answer: "no" }] })!;
  const html = render(createElement(WhyView, { choice }));
  for (const text of ["FLAC · 16-bit · 44.1 kHz", "Demo had the best quality", "a volunteer’s computer", "ready in 1.2\u00a0s", "Doesn’t have it"]) assert.ok(html.includes(text), text);
  assert.ok(!html.includes("Compare sources"), "only administrators compare");
  assert.ok(render(createElement(WhyView, { choice, onCompare: () => undefined })).includes("Compare sources"));
});

test("the numbers name each computer, and count days without gaps", () => {
  const page = sourceStats({ days: 7, sources: [{ id: "program:demo", name: "Demo", total, computers: [{ worker: null, total }, { worker: { id: "w", name: "Ada’s PC" }, total }],
    daily: [{ day: "2026-12-16", tried: 4, saved: 3, startMs: 400, speed: 1e6 }] }] })!;
  const html = render(createElement(StatsView, { page, measure: { id: "songs", label: "Songs", about: "Songs a day", text: (value: number) => `${value} songs` } as never, today: "2026-12-17" }));
  for (const text of ["75%", "0.4\u00a0s", "2.0 MB/s", "Lossless", "Had 8 of 10 songs", "25% were worse than announced", "Ada’s PC", "This server"]) assert.ok(html.includes(text), text);
  assert.deepEqual(daysUntil("2026-03-01", 3), ["2026-02-27", "2026-02-28", "2026-03-01"]);
  assert.equal(daysUntil("2026-03-01", 2, ["2026-03-02"]).at(-1), "2026-03-02", "a server that is a day ahead");
  assert.equal(helped(page, "w", "demo"), "6 songs · answers in 0.4\u00a0s · 75% worked");
  assert.equal(helped(page, "other", "demo"), "");
  assert.equal(helped(null, "w", "demo"), "");
});

test("a comparison shows what every source offered and how fast it came", () => {
  const html = render(createElement(CompareView, { result: sourceCompare({ state: "running", done: 1, total: 2, songs: [{ trackId: "1", title: "Paper Boats", artist: "Komi",
    offers: [{ source: "other", name: "Other", answer: "yes", quality: { codec: "mp3", bitrate: 320 }, startMs: 900, speed: 3.1e6, taken: true }] }] })! }));
  assert.ok(html.includes("MP3 · 320 kbit/s · ready in 0.9\u00a0s · 3.1 MB/s"));
});

test("volunteers show their plugins, and older programs say what they lack", () => {
  const worker = (change: object) => render(createElement(WorkerPlugins, { page: null, worker: normalizeWorker({ id: "w", name: "Ada’s PC", lastSeenAt: "2026-12-17T10:00:00Z", ...change }) }));
  assert.ok(worker({}).includes("from before plugins"));
  assert.ok(worker({ protocol: 3 }).includes("mint-worker plugins add"));
  const html = worker({ protocol: 3, plugins: [{ id: "demo", name: "Demo", version: "1.2", ready: false, trouble: "Sign in again." }, { name: "no id" }] });
  assert.ok(html.includes("Demo") && html.includes("Not ready") && html.includes("Sign in again."));
  assert.ok(!worker({ protocol: 3, lastSeenAt: null }).includes("Plugins"));
});

test("plugins that the launcher runs say what they bring", () => {
  assert.deepEqual(brings({ resources: ["music", "download", "video"], shelves: [], search: false }), ["Search results", "Songs to play", "Music videos"]);
});
