import assert from "node:assert/strict";
import { test } from "node:test";
import * as React from "react";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { songChoice } from "@mint/client/choosing";
import { adminVersions, albumVersions, songVersions } from "@mint/client/versions";
import { ToastProvider } from "@/components/ui/toast";
import { WhyView } from "./song-sources";
import { AlbumVersionsView, SongVersionsView } from "./song-versions";
import { VersionsView } from "./sources-versions";

function render(element: ReactElement) {
  const before = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try { return renderToStaticMarkup(createElement(ToastProvider, null, element)); }
  finally { if (before) Object.defineProperty(globalThis, "React", before); else Reflect.deleteProperty(globalThis, "React"); }
}
const nothing = () => undefined;
const version = (given: object) => ({ source: "p1", name: "Shop", level: "lossless", format: "FLAC 16-bit", proven: 212, wait: 120, state: "available", canUse: true, best: false, note: null, ...given });
const song = (given: object) => songVersions({ own: false, playing: null, versions: [], pick: null, askingDone: true, ...given });

test("a song's Versions show each plugin, what it proved, and a Use button only where one may be used", () => {
  const html = render(<SongVersionsView busy={false} onUse={nothing} versions={song({
    playing: { source: "p0", name: "Tube", level: "standard", format: "Opus 160 kbit/s" },
    versions: [version({ best: true }), version({ source: "p2", name: "Second", level: "high", format: "AAC 256 kbit/s", proven: 40, wait: 30 }),
      version({ source: "p3", name: "Liar", state: "distrusted", canUse: false }), version({ source: "p4", name: "CloudBox", state: "asking" }),
      version({ source: "p5", name: "Lower", level: "standard", canUse: false })],
    askingDone: false,
  })} />);
  assert.match(html, /Each plugin that has this song, and what its copies have proven to be\./);
  assert.match(html, />Tube<.*>Playing</, "the copy that plays comes first");
  assert.match(html, /FLAC 16-bit · proven on 212 songs · about 2 min/);
  assert.match(html, />Lossless</);
  assert.match(html, /aria-label="Use Shop’s version"[^>]*>Use</);
  assert.match(html, /aria-label="Use Second’s version"/);
  assert.doesNotMatch(html, /Use Liar|Use Lower|Use CloudBox/);
  assert.match(html, /Says lossless, but its files weren’t\. Mint won’t pick it\./);
  assert.match(html, /border-dashed[^"]*opacity-75/);
  assert.match(html, /Asking CloudBox…/);
  assert.match(html, /aria-busy="true"/);
  assert.match(html, /When nobody picks, Mint plays the best proven copy\./);
  assert.doesNotMatch(html, /for the whole album/);
  const primary = /class="([^"]*)"[^>]*aria-label="Use Shop’s version"/.exec(html)?.[1] ?? "", other = /class="([^"]*)"[^>]*aria-label="Use Second’s version"/.exec(html)?.[1] ?? "";
  assert.ok(primary.includes("bg-action") && !other.includes("bg-action"), "the best one stands out");
});

test("a picked version says how it goes, and the album's songs can all use the best plugin", () => {
  const getting = render(<SongVersionsView busy={false} onUse={nothing} onAlbum={nothing} versions={song({
    versions: [version({ source: "p0", name: "Tube", state: "playing" }), version({ state: "getting", best: true }), version({ source: "p2", name: "Wait", state: "waiting" })],
    pick: { source: "p1", state: "working" },
  })} />);
  assert.match(getting, /Getting it… about 2 min/);
  assert.match(getting, /Takes over as soon as the song stops playing/);
  assert.match(getting, />Use Shop for the whole album</);
  assert.doesNotMatch(getting, /role="status"/, "a pick under way is told in its row");
  const kept = render(<SongVersionsView busy={false} onUse={nothing} versions={song({ versions: [version({ state: "playing", source: "p0", name: "Tube" }), version({})], pick: { source: "p1", state: "nothing" } })} />);
  assert.match(kept, />Shop<.*Shop’s file wasn’t as good as it said, so the copy that plays stays\.</);
});

test("a song that isn't here yet says so instead of who plays it", () => {
  const html = render(<SongVersionsView busy={false} onUse={nothing} onAlbum={nothing} versions={song({ saving: true, askingDone: false })} />);
  assert.match(html, /still being saved/);
  assert.doesNotMatch(html, />Playing<|>Use<|No plugin has/);
});

test("the table says why it couldn't be loaded, with a button to try again", () => {
  const view = (given: object) => render(<VersionsView versions={null} whenAdded="ask" busy={false} onUse={nothing} onStop={nothing} onWhenAdded={nothing} {...given} />);
  assert.match(view({}), /aria-label="Loading"/);
  const html = view({ error: "Sources are unavailable. Try again later.", onRetry: nothing });
  assert.match(html, /role="alert".*Sources are unavailable.*>Try again</);
  assert.doesNotMatch(html, /aria-label="Loading"/);
});

test("the server's own file has no choices", () => {
  const html = render(<SongVersionsView busy={false} onUse={nothing} versions={song({ own: true, versions: [version({})] })} />);
  assert.match(html, /Your server’s own file/);
  assert.doesNotMatch(html, />Use</);
});

test("an album's Versions say how many of its songs each plugin has", () => {
  const html = render(<AlbumVersionsView busy={false} onUse={nothing} versions={albumVersions({ songs: 12, versions: [
    { source: "p1", name: "Shop", level: "lossless", has: 10, of: 12, best: true, canUse: true }, { source: "p2", name: "Tube", level: "standard", has: 12, of: 12, plays: 12, best: false, canUse: false },
    { source: "p3", name: "Slow", level: "lossless", has: 12, of: 12, getting: 5, best: false, canUse: false }, { source: "p5", name: "Later", level: "lossless", has: 12, of: 12, waiting: 12, note: "Takes over as soon as the song stops playing", best: false, canUse: false },
    { source: "p4", name: "Fake", level: "unknown", has: 12, of: 12, distrusted: true, best: false, canUse: false }] })} />);
  assert.match(html, /Has 10 of 12 songs/);
  assert.match(html, />Playing</);
  assert.match(html, /Getting 5 songs…/);
  assert.match(html, /<p class="[^"]*">Takes over as soon as the song stops playing</, "no spinner for songs that only wait");
  assert.doesNotMatch(html, /Getting 12 songs/);
  assert.match(html, /border-dashed.*Says more than its files were/);
  assert.match(html, /Has all 12 songs/);
  assert.match(html, /aria-label="Use Shop for the whole album"/);
  assert.doesNotMatch(html, /Use Tube/);
});

test("Why this one? opens the song's Versions", () => {
  const choice = songChoice({ mode: "best", reason: "Best", chosenAt: "2026-12-18T00:00:00Z", offers: [] })!;
  assert.match(render(<WhyView choice={choice} onVersions={nothing} />), />Versions</);
  assert.doesNotMatch(render(<WhyView choice={choice} />), />Versions</);
});

test("administrators see each plugin's versions, use one for all songs, and follow a run", () => {
  const versions = adminVersions({ whenAdded: "ask", rows: [
    { source: "p1", name: "Shop", level: "lossless", proven: 212, better: 1240, estimate: true, plays: 40, best: true, run: null },
    { source: "p2", name: "Second", level: "high", proven: 40, better: 300, estimate: false, plays: 10, best: false, run: { done: 214, of: 300, failed: 0, nothing: 0, paused: "storage" } },
    { source: "p3", name: "Tube", level: "standard", proven: 3000, better: 0, estimate: false, plays: 3402, most: true, best: false, run: null },
  ] });
  const html = render(<VersionsView versions={versions} whenAdded="ask" busy={false} onUse={nothing} onStop={nothing} onWhenAdded={nothing} />);
  assert.match(html, /Has proven/);
  assert.match(html, /on 212 songs/);
  assert.match(html, /up to 1,240 songs/);
  assert.match(html, /class="[^"]*bg-action[^"]*"[^>]*>Use for all 1,240</);
  assert.match(html, /214 of 300/);
  assert.match(html, />Stop</);
  assert.doesNotMatch(/<button[^>]*aria-label="Stop using[^>]*>/.exec(html)![0], /min-h-9/, "as tall as the other buttons");
  assert.match(html, /Paused: the music drive is full\./);
  assert.match(html, /Plays 3,402 songs now/);
  assert.doesNotMatch(html, /Use for all 0/);
  assert.match(html, /When a plugin with better copies is added/);
  for (const title of ["Ask me", "Use them by itself", "Never"]) assert.match(html, new RegExp(`>${title}<`));
  assert.match(html, /checked="" value="ask"/);
  assert.match(html, /Members can still pick a version of any song in its Versions sheet\./);
});
