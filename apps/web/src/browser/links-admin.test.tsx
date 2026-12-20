import assert from "node:assert/strict";
import { test } from "node:test";
import * as React from "react";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { alsoOf, pluginLink } from "@mint/client/plugin-links";
import { AlsoMark } from "@/components/ui/primitives";
import { OriginDetails } from "@/components/app/song-origin";
import { countsText, hiddenText, LinkRow, usualText } from "./links-admin";

function render(element: ReactElement) {
  const before = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try { return renderToStaticMarkup(element); }
  finally { if (before) Object.defineProperty(globalThis, "React", before); else Reflect.deleteProperty(globalThis, "React"); }
}
const nothing = () => undefined;
const cloudbox = { source: "program:cloudbox", name: "CloudBox" }, music = { source: "program:music", name: "Music" };
const side = { id: "MPREplugin_abcdefghij_-12345678", title: "Small Hours", artist: "Paper Lanterns", year: "2019", quality: { codec: "flac", bitDepth: 16, sampleRate: 44100, lossless: true } };
const link = (change: object = {}) => pluginLink({ link: {
  id: "3fbd134f-bc1b-4557-812e-066136729f37", kind: "album", state: "auto", confidence: "sure", supplier: cloudbox, describer: music,
  item: side, described: { ...side, id: "MPREb_abc123", quality: null }, evidence: [{ clue: "tracks", matched: 9, of: 10, theirs: 10 }],
  single: false, refused: 0, madeBy: null, checkedAt: "2026-12-17T10:00:00Z", ...change } })!;

test("a song or album that another source has says so in a small tag", () => {
  const also = alsoOf([{ ...cloudbox, quality: { codec: "mp3", bitrate: 320 } }, { source: "free", name: "Free music", quality: { codec: "flac" } }]);
  const html = render(createElement(AlsoMark, { also }));
  assert.match(html, />Lossless in Free music</);
  assert.match(html, /title="320 kbit\/s in CloudBox, Lossless in Free music"/);
  assert.equal(render(createElement(AlsoMark, { also: [] })), "");
});

test("a song's details say where the file is and who describes it", () => {
  const html = render(createElement(OriginDetails, { origin: { from: "CloudBox", link: null, license: null, credit: null }, described: { id: "abcdefghijk", albumId: null, artistIds: [], name: "Music" },
    also: alsoOf([{ source: "free", name: "Free music", quality: { codec: "flac" } }]) }));
  assert.match(html, /Found in.*CloudBox.*Described by.*Music.*Also in.*Free music · FLAC/);
  assert.equal(render(createElement(OriginDetails, { origin: null })), "");
});

test("administrators see both sides of a link, why, and what they can do", () => {
  const sure = render(createElement(LinkRow, { link: link(), onUndo: nothing, onTake: nothing, onByHand: nothing }));
  assert.ok(sure.includes("CloudBox") && sure.includes("Music") && sure.includes("FLAC · 16-bit · 44.1 kHz"));
  assert.ok(sure.includes("Linked by Mint · sure") && sure.includes(">Undo<") && !sure.includes(">Take<"));
  assert.ok(sure.includes("href=\"/app/album/MPREb_abc123\""), "the described album opens");
  assert.ok(sure.includes("<details") && sure.includes("9 of 10 songs in CloudBox"));
  const unsure = render(createElement(LinkRow, { link: link({ state: "unsure", confidence: "unsure", evidence: [{ clue: "doubt", why: "Two albums fit equally well." }], refused: 1 }), onUndo: nothing, onTake: nothing, onByHand: nothing }));
  assert.ok(unsure.includes(">Take<") && !unsure.includes(">Undo<") && unsure.includes("Two albums fit equally well.") && !unsure.includes("<details"), "doubts are shown at once");
  assert.ok(unsure.includes("Undone once before"));
  const none = render(createElement(LinkRow, { link: link({ state: "none", confidence: null, described: null, evidence: [] }), onUndo: nothing, onTake: nothing, onByHand: nothing }));
  assert.ok(none.includes("Not linked to anything in Music") && none.includes(">Link by hand<") && !none.includes(">Take<"));
});

test("how far Mint got, in words", () => {
  assert.equal(countsText({ auto: 100, manual: 20, unsure: 3, none: 0, waiting: 40 }), "120 linked, 3 not sure, 40 still to look at");
  assert.equal(countsText({ auto: 0, manual: 0, unsure: 0, none: 0, waiting: 0 }), "Nothing looked at yet");
  assert.equal(usualText(music), "Mint’s choice (Music)");
  assert.equal(usualText(null), "Mint’s choice (nobody)");
  assert.equal(hiddenText(1), "1 link of a source that is gone or switched off isn’t shown. It counts again when the source is back.");
  assert.match(hiddenText(1200), /^1,200 links of sources that are gone/);
});
