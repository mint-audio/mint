import assert from "node:assert/strict";
import test from "node:test";
import { THEMES, hardToRead, isLight, mintTheme, readTheme, tile, withoutCode } from "../src/theme";

test("every theme that comes with Mint is valid and easy to read", () => {
  assert.equal(new Set(THEMES.map(({ id }) => id)).size, THEMES.length);
  for (const { id, theme } of THEMES) {
    assert.deepEqual(readTheme(theme), theme, id);
    assert.deepEqual(hardToRead(theme), [], id);
  }
});

test("a theme from elsewhere keeps what is valid and can't smuggle anything in", () => {
  const read = readTheme({ ...mintTheme, roundness: 99, font: "comic", extra: "x", css: "body{display:none}" })!;
  assert.equal(read.roundness, 1);
  assert.equal(read.font, "usual");
  assert.equal("extra" in read, false);
  assert.equal(withoutCode(read).css, "");
  assert.equal(readTheme({ ...mintTheme, colors: { ...mintTheme.colors, bg: "red;}" } }), null);
  assert.equal(readTheme(null), null);
});

test("textures repeat the same way every time and light themes are told apart", () => {
  for (const { theme } of THEMES) assert.deepEqual(tile(theme), tile(theme));
  assert.equal(tile(mintTheme), null);
  assert.equal(isLight(mintTheme), false);
  assert.equal(isLight(THEMES.find(({ id }) => id === "press")!.theme), true);
});
