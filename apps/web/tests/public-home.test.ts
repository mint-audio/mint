import assert from "node:assert/strict";
import test from "node:test";
import { tileSpans } from "../src/browser/public-home";

test("the front page's tiles fill every row, whatever the server offers", () => {
  // Without mix and stations there are three tiles, with both five.
  for (let count = 3; count <= 5; count++) {
    const widths = tileSpans(count).map((span) => Number(span.replace("lg:col-span-", "")));
    let row = 0;
    for (const width of widths) { row += width; if (row > 6) assert.fail(`a tile of ${count} doesn't fit its row`); if (row === 6) row = 0; }
    assert.equal(row, 0, `${count} tiles leave a hole`);
  }
});
