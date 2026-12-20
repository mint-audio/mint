import assert from "node:assert/strict";
import test from "node:test";
import { lyricLines, lyricsUnder, parseLrc, sungLine, sungWord, translatedLines, translationPath, underLine, underState } from "../src/lyrics";

test("words fill in turn, and the last one ends with its line", () => {
  const [line, next] = parseLrc("[00:01.00]<00:01.00>Sing <00:02.00>with <00:03.00>me\n[00:03.50]Next");
  const at = (time: number) => sungWord(line!.words!, next!.time, time);
  assert.deepEqual(at(500), { index: -1, part: 0 });
  assert.deepEqual(at(1500), { index: 0, part: .5 });
  assert.deepEqual(at(2000), { index: 1, part: 0 });
  assert.deepEqual(at(3250), { index: 2, part: .5 });
  assert.deepEqual(at(9000), { index: 2, part: 1 });
  assert.deepEqual(sungWord(line!.words!, Infinity, 3500), { index: 2, part: .5 });
});

test("the sung line knows when the next one starts", () => {
  const lines = parseLrc("[00:01.00]One\n[00:02.00]Two\n[00:02.00]Both");
  assert.deepEqual(sungLine(lines, 0), { index: -1, next: 1000 });
  assert.deepEqual(sungLine(lines, 1999), { index: 0, next: 2000 });
  assert.deepEqual(sungLine(lines, 2000), { index: 2, next: undefined });
  assert.deepEqual(sungLine([], 5), { index: -1, next: undefined });
});

test("timed lines win, plain ones keep their gaps, and instrumentals have none", () => {
  assert.deepEqual(lyricLines({ syncedLyrics: "[00:01.00]One", plainLyrics: "Two" }), { timed: true, lines: [{ time: 1000, text: "One" }] });
  assert.deepEqual(lyricLines({ syncedLyrics: null, plainLyrics: "One\r\n\nTwo \n" }).lines.map((line) => line.text), ["One", "", "Two"]);
  assert.deepEqual(lyricLines({ instrumental: true, plainLyrics: "One" }), { timed: false, lines: [] });
  assert.deepEqual(lyricLines(null), { timed: false, lines: [] });
});

test("words go under a line only when they add something", () => {
  const translation = translatedLines({ language: "es", lines: { Hola: "Hello", "Oh yeah": "Oh Yeah" } });
  assert.equal(underLine("translation", "Hola", translation), "Hello");
  assert.equal(underLine("translation", "Oh yeah", translation), undefined);
  assert.equal(underLine("translation", "constructor", translation), undefined);
  assert.equal(underLine("latin", "사랑"), "sarang");
  assert.equal(underLine(null, "사랑", translation), undefined);
  assert.throws(() => translatedLines({ error: "no" }));
  assert.equal(translationPath("a", "pt-BR"), "/api/player/lyrics/a/translation?to=pt");
});

test("a choice only counts for songs that can follow it", () => {
  assert.deepEqual(underState("translation", false, true, false), { choice: null, failed: false, note: null });
  assert.equal(underState("latin", true, false, false).choice, null);
  assert.equal(underState("translation", true, true, false).note, "Translating…");
  assert.equal(underState("translation", true, true, true).failed, true);
  assert.equal(underState("translation", true, true, true, new Map()).note, "Already in your language");
  assert.equal(underState("translation", true, true, true, new Map([["Hola", "Hello"]])).note, null);
});

test("one choice at a time, and the same tap turns it off", () => {
  let calls = 0;
  const stop = lyricsUnder.subscribe(() => calls++);
  lyricsUnder.toggle("latin"); lyricsUnder.toggle("translation");
  assert.equal(lyricsUnder.get(), "translation");
  lyricsUnder.toggle("translation");
  assert.equal(lyricsUnder.get(), null);
  stop(); lyricsUnder.toggle("latin"); lyricsUnder.toggle("latin");
  assert.equal(calls, 3);
});
