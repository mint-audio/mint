import assert from "node:assert/strict";
import test from "node:test";
import { alsoLabel, alsoOf, bestAlso, clueText, describedArtistOf, describedLines, describedOf, savedSongId, songInfoPath, withoutTwins, linkCandidates, linkCandidatesPath, linkStateText, pluginLink, pluginLinkPath, pluginLinksPage, pluginLinksPath, qualityWord } from "../src/plugin-links";
import { qualitySchema } from "../src/choosing";

const quality = (given: object) => qualitySchema.parse(given);
const cloudbox = { source: "program:cloudbox", name: "CloudBox" };

test("another source's copy is said in a few words", () => {
  assert.equal(qualityWord(quality({ codec: "flac", sampleRate: 96000, bitDepth: 24 })), "Hi-res");
  assert.equal(qualityWord(quality({ codec: "flac", sampleRate: 44100, bitDepth: 16 })), "Lossless");
  assert.equal(qualityWord(quality({ codec: "mp3", lossless: false, bitrate: 320.4 })), "320 kbit/s");
  assert.equal(qualityWord(quality({ bytes: 5 })), null);
  assert.equal(alsoLabel({ name: "CloudBox", quality: quality({ codec: "alac" }) }), "Lossless in CloudBox");
  assert.equal(alsoLabel({ name: "CloudBox", quality: null }), "Also in CloudBox");
});

test("of several copies the best is named, and nonsense is left out", () => {
  const also = alsoOf([{ ...cloudbox, quality: { codec: "mp3", bitrate: 320 } }, { source: "free", name: "Free music", quality: { codec: "flac" } }, { name: "No source" }, null, "x"]);
  assert.deepEqual(also.map(({ name }) => name), ["CloudBox", "Free music"]);
  assert.equal(bestAlso(also)?.name, "Free music");
  assert.equal(bestAlso([]), null);
  assert.deepEqual(alsoOf(undefined), []);
});

const side = { id: "MPREplugin_abcdefghij_-12345678", title: "Small Hours", artist: "Paper Lanterns", picture: "/api/plugins/x/picture?url=a" };
const link = {
  id: "3fbd134f-bc1b-4557-812e-066136729f37", kind: "album", state: "auto", confidence: "sure", supplier: cloudbox, describer: { source: "program:music", name: "Music" },
  item: side, described: { ...side, id: "MPREb_abc123" },
  evidence: [{ clue: "album" }, { clue: "tracks", matched: 9, of: 10, theirs: 10 }, { clue: "isrc" }, { clue: "who knows" }, { clue: "length", off: -1 }],
  single: false, refused: 0, madeBy: null, checkedAt: "2026-12-17T10:00:00Z",
};

test("administrators read why a link is there", () => {
  const read = pluginLink({ link });
  assert.ok(read);
  assert.deepEqual(read.evidence.map(({ clue }) => clue), ["album", "tracks", "isrc"], "what makes no sense is left out");
  const names = { supplier: "CloudBox", describer: "Music" };
  assert.deepEqual(read.evidence.map((clue) => clueText(clue, names)), ["The same album", "9 of 10 songs in CloudBox are songs of the album in the same order; it has 10", "The same recording number (ISRC)"]);
  assert.equal(clueText({ clue: "explicit", file: null, described: false }, names), "CloudBox’s copy doesn’t say whether it’s explicit, Music’s is marked clean");
  assert.equal(clueText({ clue: "length", off: 1 }, names), "1 second apart");
  assert.equal(clueText({ clue: "songs", linked: 14, of: 15 }, names), "14 of 15 linked songs in CloudBox are by this artist");
  assert.equal(linkStateText(read), "Linked by Mint · sure");
  assert.equal(linkStateText({ state: "manual", confidence: null }), "Linked by hand");
  assert.equal(pluginLink({ link: { ...link, state: "maybe" } }), null);
  assert.equal(pluginLink({ link: { ...link, state: "none", described: null } })?.described, null);
});

test("the page of links, its pairs and candidates", () => {
  const counts = { auto: 3, manual: 1, unsure: 2, none: 4, waiting: 9 };
  const page = pluginLinksPage({ links: [link, { id: "x" }], next: "n", counts, pairs: [{ supplier: cloudbox, describedBy: null, describer: { source: "program:music", name: "Music" }, counts }], describers: [{ source: "program:music", name: "Music" }] });
  assert.ok(page);
  assert.equal(page.links.length, 1);
  assert.equal(page.pairs[0]!.describedBy, null);
  assert.equal(page.counts.hidden, 0, "an older server hides nothing");
  assert.equal(page.pairs[0]!.usual, null);
  const hiding = pluginLinksPage({ links: [], counts: { ...counts, hidden: 7 }, pairs: [{ supplier: cloudbox, describedBy: null, describer: null, usual: { source: "program:music", name: "Music" }, counts }] });
  assert.equal(hiding?.counts.hidden, 7);
  assert.equal(hiding?.pairs[0]!.usual?.name, "Music");
  assert.equal(pluginLinksPage({ links: [] }), null, "without counts it is no such page");
  assert.equal(linkCandidates({ candidates: [{ described: side, confidence: "likely", evidence: [{ clue: "title" }] }, { described: {} }] })?.candidates.length, 1);
  assert.equal(pluginLinksPath(), "/api/admin/plugin-links");
  assert.equal(pluginLinksPath({ state: "unsure", q: "a b", kind: undefined }), "/api/admin/plugin-links?state=unsure&q=a+b");
  assert.equal(pluginLinkPath("a/b"), "/api/admin/plugin-links/a%2Fb");
  assert.equal(linkCandidatesPath("abcdefghijk", "Night Bus"), "/api/admin/plugin-links/candidates?item=abcdefghijk&q=Night+Bus");
});

test("a song from a plugin that the catalog also has is there once, and says where else it is", () => {
  const lossless = { ...cloudbox, quality: quality({ codec: "flac" }) };
  const catalog = [{ id: "a" }, { id: "b", also: [lossless] }, { id: "c" }];
  const plugins = [{ id: "b", also: [lossless] }, { id: "a", also: [{ source: "free", name: "Free music", quality: null }] }, { id: "d" }, { id: "d" }];
  const { catalog: known, plugins: own } = withoutTwins(catalog, plugins, ({ id }) => id);
  assert.deepEqual(known.map(({ id }) => id), ["a", "b", "c"]);
  assert.deepEqual(own.map(({ id }) => id), ["d"]);
  assert.deepEqual(known.map(({ also }) => (also ?? []).map(({ name }) => name)), [["Free music"], ["CloudBox"], []]);
  assert.equal(catalog[0]!.also, undefined, "the rows given stay as they are");
});

test("a song's details say who describes it and who else has it", () => {
  const described = describedOf({ id: "abcdefghijk", albumId: "MPREb_x", artistIds: ["UCx"], name: "Music" });
  assert.deepEqual(describedLines(described, [{ ...cloudbox, quality: quality({ codec: "flac", bitDepth: 24, sampleRate: 96000, lossless: true }) }, { source: "free", name: "Free music", quality: null }]), [
    { label: "Described by", text: "Music" }, { label: "Also in", text: "CloudBox · FLAC · 24-bit · 96 kHz" }, { label: "Also in", text: "Free music" }]);
  assert.equal(describedOf({ albumId: "x" }), null);
  assert.deepEqual(describedLines(describedOf({ id: "x" }), []), [], "without a name there is nobody to name");
});

test("a saved song that is linked has the artist of the song that describes it", () => {
  assert.equal(describedArtistOf({ track: { described: { id: "abcdefghijk", artistIds: ["not one", "UCpaperlanterns000000000"], name: "Music" } } }), "UCpaperlanterns000000000");
  assert.equal(describedArtistOf({ track: { described: { id: "abcdefghijk", artistIds: [] } } }), null);
  assert.equal(describedArtistOf({ track: { described: null } }), null);
  assert.equal(describedArtistOf(null), null);
  assert.ok(savedSongId("7b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c") && !savedSongId("yt:abcdefghijk") && !savedSongId(null));
  assert.equal(songInfoPath("7b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c"), "/api/player/info/7b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c");
});
