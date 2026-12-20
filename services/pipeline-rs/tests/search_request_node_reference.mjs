import { readFileSync } from "node:fs";
import { z } from "zod";
import { catalogTextMatches, foldCatalogText, searchCatalog } from "../../../packages/core/test-fixtures/catalog/catalog-client.ts";

const { queries, rows } = JSON.parse(readFileSync(0, "utf8"));
const env = { MINT_CATALOG_URL: "http://catalog.test" };
const log = () => {};
const results = [];
for (const query of queries) {
  try {
    const text = z.string().trim().min(2).max(100).parse(query);
    const result = await searchCatalog(text, {
      env, log, fetcher: async () => Response.json({ mode: "hybrid", results: [] }),
    });
    if (result.status !== "ok") throw new Error("catalog reference failed");
    results.push(result.items.length ? "unexpected_match" : "not_found");
  } catch {
    results.push("invalid");
  }
}
const entities = [];
for (const row of rows) {
  const found = await searchCatalog("Alpha Artist", {
    env, log, fetcher: async () => Response.json({ mode: "hybrid", results: [row] }),
  });
  entities.push(found.status === "ok");
}
const loneBody = '{"mode":"hybrid","results":[{"key":"k","source":"musicbrainz","kind":"song",' +
  '"provider_id":"00000000-0000-0000-0000-000000000001","title":"Alpha\\ud800","artist":"Artist"}]}';
const lone = await searchCatalog("Alpha Artist", { env, log, fetcher: async () => new Response(loneBody) });
if (lone.status !== "ok") throw new Error("surrogate fixture was rejected");
const surrogateBounds = [];
for (const [field, length, escaped] of [
  ["title", 1000, "\\ud800"], ["title", 1001, "\\ud800"],
  ["genres", 100, "\\ud800"], ["genres", 101, "\\ud800"],
  ["title", 1000, "\\ud83c\\udfb5"], ["title", 1001, "\\ud83c\\udfb5"],
]) {
  const title = field === "title" ? escaped.repeat(length) : "Alpha";
  const genre = field === "genres" ? escaped.repeat(length) : "fixture";
  const body = '{"mode":"hybrid","results":[{"key":"k","source":"musicbrainz","kind":"song",' +
    '"provider_id":"00000000-0000-0000-0000-000000000001","title":"' + title +
    '","artist":"Artist","genres":["' + genre + '"]}]}';
  const found = await searchCatalog("Alpha Artist", { env, log, fetcher: async () => new Response(body) });
  surrogateBounds.push(found.status === "ok");
}
console.log(JSON.stringify({
  queries: results,
  entities,
  astralPrefix: catalogTextMatches("𐐀", "𐐨x"),
  lone: { folded: foldCatalogText(lone.items[0].title), matched: lone.items[0].matched },
  surrogateBounds,
}));
