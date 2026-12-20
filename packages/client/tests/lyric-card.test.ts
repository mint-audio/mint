import assert from "node:assert/strict";
import test from "node:test";
import { blurhashColor, CARD, cardColors, lyricCard } from "../src/lyric-card";

const card = (line: string) => lyricCard({ line, title: "Song", artist: "Singer", art: true });
const words = (line: string) => card(line).texts.slice(2, -1);

test("a short line is large, a long one shrinks, and every word is kept", () => {
  const short = words("Hold the note"), long = words("Paper lanterns over the bay and the tide hums back ".repeat(5).trim());
  assert.ok(short[0]!.size > long[0]!.size);
  assert.equal(short.map((text) => text.text).join(" "), "Hold the note");
  assert.equal(long.map((text) => text.text).join(" ").split(" ").length, 50);
});

test("nothing leaves the picture, whatever the line", () => {
  for (const line of ["가나다라마바사".repeat(12), "a".repeat(400), "word ".repeat(400), "🎵", ""]) {
    for (const text of card(line).texts) assert.ok(text.y > 0 && text.y <= CARD.height, line.slice(0, 20));
  }
  assert.match(words("word ".repeat(400)).at(-1)!.text, /…$/);
  assert.match(lyricCard({ line: "x", title: "A very long fictional title that goes on and on", artist: "", art: true }).texts[0]!.text, /…$/);
});

test("the cover's colour is kept, and a grey cover stays grey", () => {
  const light = (hex: string) => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));
  const [r, g, b] = light(cardColors([200, 40, 40]).from);
  assert.ok(r! > g! * 2 && r! > b! * 2);
  assert.equal(new Set(light(cardColors([128, 128, 128]).from)).size, 1);
  assert.match(cardColors([0, 0, 0]).to, /^#[0-9a-f]{6}$/);
});

test("a blurhash gives its average colour, and rubbish gives none", () => {
  assert.deepEqual(blurhashColor("00TI:j"), [255, 0, 0]);
  assert.equal(blurhashColor("00"), undefined);
  assert.equal(blurhashColor(null), undefined);
});
