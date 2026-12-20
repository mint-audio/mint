import assert from "node:assert/strict";
import { test } from "node:test";
import { splitArtists } from "../src/components/app/music-links";

test("splitArtists lists credited artists without breaking band names", () => {
  assert.deepEqual(splitArtists("Halsey, Billie Eilish"), ["Halsey", "Billie Eilish"]);
  assert.deepEqual(splitArtists("A & B", ["UC1", "UC2"]), ["A", "B"]);
  assert.deepEqual(splitArtists("Simon & Garfunkel", ["UC1"]), ["Simon & Garfunkel"]);
  assert.deepEqual(splitArtists("Simon & Garfunkel"), ["Simon & Garfunkel"]);
  assert.deepEqual(splitArtists("Tyler, The Creator"), ["Tyler, The Creator"]);
});
