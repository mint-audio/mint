// Update the standalone browser search mask from the Unicode 16.0 UCD.
import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";

const source = "https://www.unicode.org/Public/16.0.0/ucd/extracted/DerivedGeneralCategory.txt";
const sha256 = "7676ab755a41ef82108460238569e60ad65c191ddafe61b36c6765ec1353f293";
const response = await fetch(source);
if (!response.ok) throw new Error(`Unicode data download failed: ${response.status}`);
const bytes = Buffer.from(await response.arrayBuffer());
if (createHash("sha256").update(bytes).digest("hex") !== sha256) throw new Error("Unicode data checksum mismatch");
const entries = [];
for (const line of bytes.toString("utf8").split(/\r?\n/)) {
  const match = /^([0-9A-F]+)(?:\.\.([0-9A-F]+))?\s*;\s*Cn\s*#/.exec(line);
  if (!match) continue;
  const start = parseInt(match[1], 16);
  const end = parseInt(match[2] ?? match[1], 16);
  entries.push([start, end]);
}
entries.sort((a, b) => a[0] - b[0]);
const ranges = [];
for (const [start, end] of entries) {
  const last = ranges.at(-1);
  if (last && last[1] + 1 >= start) last[1] = Math.max(last[1], end);
  else ranges.push([start, end]);
}
if (!ranges.length) throw new Error("No unassigned Unicode ranges found");
const target = new URL("../../../packages/core/test-fixtures/catalog/catalog-search-terms.ts", import.meta.url);
const original = await readFile(target, "utf8");
const begin = "// BEGIN Unicode 16.0.0 General_Category=Cn";
const end = "// END Unicode 16.0.0 General_Category=Cn";
const before = original.indexOf(begin);
const after = original.indexOf(end);
if (before < 0 || after <= before || original.indexOf(begin, before + 1) !== -1 || original.indexOf(end, after + 1) !== -1) {
  throw new Error("Missing or duplicate generated range markers");
}
const table = `${begin}\nexport const UNICODE_16_UNASSIGNED: readonly (readonly [number, number])[] = [\n` +
  ranges.map(([start, finish]) => `  [0x${start.toString(16)}, 0x${finish.toString(16)}],\n`).join("") + "];\n";
await writeFile(target, original.slice(0, before) + table + original.slice(after));
