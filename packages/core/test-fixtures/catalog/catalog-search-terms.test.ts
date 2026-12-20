import assert from "node:assert/strict";
import test from "node:test";
import { searchTerms, UNICODE_16_UNASSIGNED } from "./catalog-search-terms";

test("search terms preserve normalization, order, deduplication and the 12-term cap", () => {
  assert.deepEqual(searchTerms("Beyoncé — HALO (live) halo"), ["beyonce", "halo", "live"]);
  assert.deepEqual(searchTerms("one two three four five six seven eight nine ten eleven twelve thirteen"), [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
  ]);
  assert.deepEqual(searchTerms("𐐀 \ud800 A\u0301"), ["𐐨", "a"]);
});

test("Unicode 16 unassigned characters are separators before normalization", () => {
  // U+A7F1 gained a compatibility decomposition to S in Unicode 17.
  assert.deepEqual(searchTerms("before\ua7f1after \ua7f1 \u{1c89}"), ["before", "after", "\u{1c8a}"]);
  assert.deepEqual(searchTerms("a\u0378b\ufdd0c\u{10ffff}d"), ["a", "b", "c", "d"]);
  assert.deepEqual(searchTerms(`x${"a".repeat(100)}z`).join(""), `x${"a".repeat(100)}z`);
  assert.deepEqual(searchTerms(`a${" ".repeat(98)}\u{10940}b`.slice(0, 100)), ["a"]);
});

test("unassigned mask is sorted, merged, and excludes surrogates", () => {
  for (let i = 0; i < UNICODE_16_UNASSIGNED.length; i++) {
    const [start, end] = UNICODE_16_UNASSIGNED[i]!;
    assert.ok(start <= end && (end < 0xd800 || start > 0xdfff));
    if (i) assert.ok(UNICODE_16_UNASSIGNED[i - 1]![1] + 1 < start);
  }
});

test("mask matches the runtime's Unicode 16 Cn category", { skip: process.versions.unicode !== "16.0" }, () => {
  let index = 0;
  for (let point = 0; point <= 0x10ffff; point++) {
    if (point >= 0xd800 && point <= 0xdfff) continue;
    while (index < UNICODE_16_UNASSIGNED.length && UNICODE_16_UNASSIGNED[index]![1] < point) index++;
    const included = index < UNICODE_16_UNASSIGNED.length && UNICODE_16_UNASSIGNED[index]![0] <= point;
    assert.equal(included, /\p{Cn}/u.test(String.fromCodePoint(point)), `U+${point.toString(16)}`);
  }
});
