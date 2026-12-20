import assert from "node:assert/strict";
import { test } from "node:test";
import { qrPath } from "../src/qr.ts";

test("a QR code is drawn as runs of dark squares inside a quiet edge", () => {
  assert.deepEqual(qrPath([1, 1, 0, 0, 0, 0, 1, 0, 1]), { box: 7, path: "M2 2h2v1h-2zM2 4h1v1h-1zM4 4h1v1h-1z" });
});
