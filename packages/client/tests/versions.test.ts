import assert from "node:assert/strict";
import test from "node:test";
import { mySources, sourceSettings } from "../src/choosing";
import {
  adminVersions, albumAsked, albumHas, albumNote, albumPace, albumPlays, albumRef, albumVersions, albumVersionsPath, betterLine, forAlbum, keepAsking, keepAskingAlbum, levelWord, lostPick, pickLine, pickOf,
  provenLine, refusedLine, runAsked, runLine, runNote, songPace, songVersions, songVersionsPath, useAllLabel, versionDetail, versionNote, versionRows, waitLabel, watch,
  AUTO_WARNING, autoDetail, useAllDetail, useAllWarning,
} from "../src/versions";

const version = (given: object) => ({ source: "p1", name: "Shop", level: "lossless", format: "FLAC 16-bit", proven: 212, wait: 120, state: "available", canUse: true, best: false, note: null, ...given });

test("a song's versions are read from what the server says, and odd rows are left out", () => {
  const read = songVersions({ own: false, playing: { source: "p2", name: "Tube", level: "standard", format: "Opus 160 kbit/s", detail: null },
    versions: [version({ best: true }), { source: "", name: "Bad" }, version({ source: "p3", name: "Odd", level: "loud", state: "strange" })], pick: null, askingDone: false })!;
  assert.equal(read.versions.length, 2);
  assert.equal(read.versions[1]!.level, "unknown");
  assert.equal(read.versions[1]!.state, "available");
  assert.equal(songVersions({ versions: "no" })?.versions.length, 0);
  assert.equal(songVersions(null), null);
  assert.equal(songVersionsPath("a/b"), "/api/sources/songs/a%2Fb/versions");
  assert.deepEqual(pickOf({ pick: { source: "p1", state: "waiting" } }), { source: "p1", state: "waiting", why: null });
  assert.equal(pickOf({}), null);
});

test("the copy that plays comes first, also when its plugin no longer lists it", () => {
  const playing = { source: "p2", name: "Tube", level: "standard", format: "Opus" };
  const gone = versionRows(songVersions({ playing, versions: [version({})], askingDone: true })!);
  assert.deepEqual(gone.map(({ source, state }) => [source, state]), [["p2", "playing"], ["p1", "available"]]);
  const old = versionRows(songVersions({ playing: { source: null, name: "Mint", level: "unknown", format: null }, versions: [version({})], askingDone: true })!);
  assert.deepEqual(old.map(({ name, state }) => [name, state]), [["Mint", "playing"], ["Shop", "available"]]);
  const listed = versionRows(songVersions({ playing, versions: [version({}), version({ source: "p2", state: "playing" })], askingDone: true })!);
  assert.deepEqual(listed.map(({ source }) => source), ["p2", "p1"]);
});

test("Mint asks again while plugins answer or a pick is under way", () => {
  const read = (given: object) => songVersions({ versions: [], askingDone: true, ...given })!;
  assert.equal(keepAsking(read({})), false);
  assert.equal(keepAsking(read({ askingDone: false })), true);
  assert.equal(keepAsking(read({ pick: { source: "p1", state: "working" } })), true);
  assert.equal(keepAsking(read({ pick: { source: "p1", state: "done" } })), false);
  assert.equal(keepAsking(read({ versions: [version({ state: "waiting" })] })), true);
  // A pick that only waits can take hours, so Mint is in no hurry then.
  assert.equal(songPace(read({ askingDone: false, versions: [version({ state: "waiting" })] })), 2000);
  assert.equal(songPace(read({ pick: { source: "p1", state: "waiting" }, versions: [version({ state: "getting" })] })), 2000);
  assert.ok(songPace(read({ pick: { source: "p1", state: "waiting" }, versions: [version({ state: "waiting" })] })) === 5000);
  // A song that is still being saved is asked about until it is here.
  const saving = songVersions({ own: false, saving: true, playing: null, versions: [], pick: null, askingDone: false })!;
  assert.ok(saving.saving && keepAsking(saving) && versionRows(saving).length === 0);
});

test("levels, details and states are told in plain words", () => {
  assert.deepEqual(["studio", "lossless", "high", "standard", "unknown"].map((level) => levelWord(level as never)), ["Studio", "Lossless", "High", "Standard", null]);
  assert.deepEqual([1, 20, 120, 7200].map(waitLabel), ["a few seconds", "under a minute", "about 2 min", "about 2 h"]);
  assert.equal(versionDetail(version({}) as never), "FLAC 16-bit · proven on 212 songs · about 2 min");
  assert.equal(versionDetail(version({ format: null, proven: 1, wait: null }) as never), "proven on 1 song");
  assert.equal(versionDetail(version({ proven: 0 }) as never), "FLAC 16-bit · not proven yet · about 2 min");
  assert.equal(versionDetail(version({ state: "playing" }) as never), "FLAC 16-bit");
  assert.equal(versionNote(version({ state: "asking", name: "CloudBox" }) as never), "Asking CloudBox…");
  assert.equal(versionNote(version({ state: "getting" }) as never), "Getting it… about 2 min");
  assert.equal(versionNote(version({ state: "getting", wait: 4 }) as never), "Getting it… a few seconds");
  assert.equal(versionNote(version({ state: "waiting" }) as never), "Takes over as soon as the song stops playing");
  assert.equal(versionNote(version({ state: "distrusted" }) as never), "Says lossless, but its files weren’t. Mint won’t pick it.");
  assert.equal(versionNote(version({ state: "distrusted", note: "From the server." }) as never), "From the server.");
  assert.equal(versionNote(version({}) as never), null);
  assert.equal(pickLine({ source: "p1", state: "nothing", why: null }, "Shop"), "Shop’s file wasn’t as good as it said, so the copy that plays stays.");
  assert.equal(pickLine({ source: "p1", state: "done", why: "Better." }, "Shop"), null);
  assert.equal(pickLine({ source: "p1", state: "working", why: null }, "Shop"), null);
  assert.equal(pickLine({ source: "p1", state: "failed", why: "Disk full." }, "Shop"), "Disk full.");
  assert.match(refusedLine(429), /today/);
  assert.match(refusedLine(403), /at least as good/);
});

test("a pick that didn't work out is told in its row, or above when its plugin is gone", () => {
  const read = (given: object) => songVersions({ versions: [version({ source: "p0", state: "playing" }), version({})], askingDone: true, pick: { source: "p1", state: "nothing" }, ...given })!;
  assert.match(versionRows(read({}))[1]!.note!, /wasn’t as good/);
  assert.equal(versionRows(read({ versions: [version({ note: "From the server." })] }))[0]!.note, "From the server.");
  assert.equal(lostPick(read({})), null);
  assert.match(lostPick(read({ pick: { source: "p9", state: "failed" } }))!, /didn’t work/);
  for (const state of ["waiting", "working"]) assert.match(lostPick(read({ pick: { source: "p9", state } }))!, /on its way/);
  assert.equal(lostPick(read({ pick: { source: "p9", state: "done" } })), null);
  assert.equal(forAlbum(versionRows(read({}))), undefined);
  assert.equal(forAlbum([version({ source: "a", state: "getting" }), version({ source: "b", best: true })] as never)?.source, "b");
  assert.equal(forAlbum([version({ source: "a", state: "getting" })] as never)?.source, "a");
  const plays = [version({ source: "a", state: "playing", canUse: false, best: false })] as never;
  assert.equal(forAlbum(plays, { source: "a", state: "done", why: null })?.source, "a");
  assert.equal(forAlbum(plays, { source: "b", state: "done", why: null }) ?? forAlbum(plays), undefined);
});

test("an album's versions say how many of its songs each plugin has", () => {
  assert.deepEqual(albumRef("al_1"), { kind: "library", id: "al_1" });
  assert.deepEqual(albumRef("MPREb_abc"), { kind: "catalog", id: "MPREb_abc" });
  assert.deepEqual(albumRef("MPREplugin_abc"), { kind: "plugin", id: "MPREplugin_abc" });
  assert.equal(albumVersionsPath(albumRef("al 1")), "/api/sources/albums/versions?kind=library&id=al%201");
  const read = albumVersions({ versions: [{ source: "p1", name: "Shop", level: "lossless", has: 10, of: 12, best: true, canUse: true }], songs: 12, askingDone: false })!;
  assert.equal(read.askingDone, false);
  assert.equal(albumVersions({ versions: [], songs: 0 })?.askingDone, true);
  assert.equal(albumHas(read.versions[0]!), "Has 10 of 12 songs");
  assert.equal(albumHas({ has: 3, of: 3, plays: 3 }), "Has all 3 songs");
  assert.equal(albumHas({ has: 12, of: 12, plays: 4 }), "Has all 12 songs · plays 4 now");
  assert.ok(albumPlays({ plays: 3, of: 3 }) && !albumPlays({ plays: 0, of: 0 }) && !albumPlays({ plays: 2, of: 3 }));
  assert.equal(albumNote({ getting: 5, waiting: 0, note: null, distrusted: false }), "Getting 5 songs…");
  assert.equal(albumNote({ getting: 5, waiting: 7, note: "Takes over as soon as the song stops playing", distrusted: false }), "Getting 5 songs… 7 more wait.");
  assert.equal(albumNote({ getting: 0, waiting: 12, note: "Waiting for room on the server", distrusted: false }), "Waiting for room on the server");
  assert.equal(albumNote({ getting: 0, waiting: 12, note: null, distrusted: false }), "Takes over as soon as the song stops playing");
  assert.equal(albumNote({ getting: 0, waiting: 0, note: null, distrusted: true }), "Says more than its files were. Mint won’t pick it.");
  assert.equal(albumNote(read.versions[0]!), null);
  assert.ok(keepAskingAlbum(read) && keepAskingAlbum({ ...read, askingDone: true, versions: [{ ...read.versions[0]!, getting: 2 }] }) && !keepAskingAlbum({ ...read, askingDone: true }));
  const waits = { ...read, askingDone: true, versions: [{ ...read.versions[0]!, waiting: 2 }] };
  assert.ok(keepAskingAlbum(waits) && albumPace(waits) === 5000 && albumPace(read) === 2000);
  assert.equal(albumAsked({ asked: 9, already: 1, none: 2 }, "Shop"), "Getting 9 songs from Shop. The copies that play now stay until then.");
  assert.equal(albumAsked({ asked: 0, already: 3, none: 0 }, "Shop"), "These songs are already as good as Shop’s.");
  assert.equal(albumAsked({ asked: 0, already: 0, none: 3 }, "Shop"), "Shop doesn’t have these songs.");
  assert.equal(albumAsked(null, "Shop"), "None of these songs are in Mint yet.");
});

test("watching asks again until there is nothing left to wait for, and stops when told", async () => {
  const answers = [{ askingDone: false }, { askingDone: false }, { askingDone: true }];
  let asked = 0;
  const shown: boolean[] = [];
  await new Promise<void>((done) => watch({ load: async () => answers[asked++], read: songVersions, again: keepAsking, every: 1,
    show: (value) => { shown.push(value.askingDone); if (value.askingDone) setTimeout(done, 10); } }));
  assert.deepEqual(shown, [false, false, true]);
  assert.equal(asked, 3);
  let more = 0;
  const stop = watch({ load: async () => { more++; return { askingDone: false }; }, read: songVersions, again: keepAsking, show: () => {}, every: 1 });
  stop();
  await new Promise((done) => setTimeout(done, 20));
  assert.equal(more, 1);
  const failures: unknown[] = [];
  watch({ load: async () => ({ nonsense: true, versions: 5, askingDone: "x" }), read: () => null, again: () => true, show: () => {}, failed: (error) => failures.push(error), every: 1 });
  await new Promise((done) => setTimeout(done, 20));
  assert.equal(failures.length, 1);
  // Once something is shown, a lost connection now and then is fine; five in a row are not.
  let round = 0;
  const lost: unknown[] = [];
  watch({ load: async () => { if (++round === 2) throw new Error("offline"); if (round > 3) throw new Error("gone"); return { askingDone: false }; }, read: songVersions, again: keepAsking, show: () => {}, failed: (error) => lost.push(error), every: 1 });
  await new Promise((done) => setTimeout(done, 60));
  assert.equal(round, 8);
  assert.equal(lost.length, 1);
});

test("the admin table reads plugins, runs and what happens when one is added", () => {
  const read = adminVersions({ rows: [
    { source: "p1", name: "Shop", level: "lossless", proven: 212, better: 1240, estimate: true, plays: 40, best: true, run: { done: 214, of: 1240, failed: 1, nothing: 2, paused: "listening" } },
    { source: "p2", name: "Tube", level: "standard", proven: 3000, better: 0, estimate: false, plays: 3402, most: true, best: false, run: null },
  ], whenAdded: "odd" })!;
  assert.equal(read.whenAdded, "ask");
  assert.equal(betterLine({ ...read.rows[0]!, run: null }), "up to 1,240 songs");
  assert.equal(betterLine({ ...read.rows[0]!, run: null, estimate: false }), "1,240 songs");
  // While it goes on, the server counts only songs that aren't in line.
  assert.equal(betterLine({ ...read.rows[0]!, better: 0, estimate: false }), "up to 1,026 songs");
  assert.equal(betterLine(read.rows[1]!), "Plays 3,402 songs now");
  assert.equal(betterLine({ ...read.rows[1]!, most: false }), "None");
  assert.equal(provenLine(read.rows[0]!), "on 212 songs");
  assert.equal(provenLine({ proven: 0, level: "unknown", distrusted: false }), "Not proven yet");
  assert.equal(provenLine({ proven: 2, level: "unknown", distrusted: false }), "Not proven yet");
  assert.equal(provenLine({ proven: 1, level: "unknown", distrusted: true }), "Says more than its files were");
  assert.equal(useAllLabel(1240), "Use for all 1,240");
  assert.equal(runLine(read.rows[0]!.run!), "214 of 1,240");
  assert.equal(runNote(read.rows[0]!.run!), "Waiting for songs that are playing.");
  assert.equal(runNote({ done: 1, of: 2, failed: 1, nothing: 2, paused: null }), "2 songs weren’t really better · 1 didn’t work");
  assert.equal(runNote({ done: 1, of: 2, failed: 0, nothing: 0, paused: null }), null);
  assert.match(runNote({ done: 0, of: 2, failed: 0, nothing: 0, paused: "turn" })!, /after the other plugin/);
  assert.match(runNote({ done: 0, of: 2, failed: 0, nothing: 0, paused: "plugin" })!, /doesn’t answer/);
  // Pressing it either shows a run in the table, or says that there was nothing to do.
  const shop = { source: "p1", name: "Shop" }, row = { ...shop, level: "lossless", better: 0 };
  assert.equal(runAsked({ rows: [{ ...row, run: { done: 0, of: 9, paused: "turn" } }], queued: 0, later: 9 }, shop), null);
  assert.match(runAsked({ rows: [{ ...row, run: null }], queued: 0, later: 0 }, shop)!, /nothing better/);
  assert.equal(adminVersions({ rows: [{ source: "p1", name: "Shop", run: { paused: "odd" } }] })?.rows[0]?.run?.paused, null);
});

test("before all songs are replaced, the storage that takes is said", () => {
  const table = (space: unknown, free: unknown) => adminVersions({ free, rows: [{ source: "p1", name: "Shop", better: 1240, space }, { source: "p2", name: "Tube", most: true, space: 9e12 }] })!;
  const read = table(70e9, 213e9);
  assert.equal(useAllWarning(read.rows[0]!), "Replace up to 1,240 songs with Shop’s copies?");
  assert.match(useAllDetail(read.rows[0]!, read.free), /^This could take up to 70 GB more storage\. 213 GB are free\. It replaces songs nobody picked too\./);
  assert.match(useAllDetail(table(200e9, 213e9).rows[0]!, 213e9), /so the music drive could fill up\./);
  assert.ok(AUTO_WARNING && autoDetail(read).includes("up to 70 GB more storage"));
  // A server that doesn't say, and a table that didn't load.
  assert.equal(table(undefined, undefined).free, null);
  for (const said of [autoDetail(null), autoDetail(table(undefined, undefined))]) assert.match(said, /often several times as big\. Switching/);
});

test("the server's settings say what happens when a plugin with better copies is added", () => {
  const base = { mode: "best", membersChoose: true, lookMs: 2000, highest: "cd", sources: [] };
  assert.equal(sourceSettings(base)?.whenAdded, "ask");
  assert.equal(sourceSettings({ ...base, whenAdded: "auto" })?.whenAdded, "auto");
});

test("menus offer Versions where the server says that songs may have another", () => {
  const mine = { mayChoose: true, server: { mode: "best", highest: "cd" }, sources: [{ id: "a", name: "A" }] };
  assert.equal(mySources({ ...mine, versions: true })?.versions, true);
  assert.equal(mySources({ ...mine, sources: [...mine.sources, { id: "b", name: "B" }] })?.versions, false, "a server from before versions");
});
