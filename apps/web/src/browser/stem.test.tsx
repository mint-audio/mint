import assert from "node:assert/strict";
import test from "node:test";
import { renderToStaticMarkup } from "react-dom/server";
import { SignIn, StemRow, readStem, stemHref, stemTrouble } from "./stem";

const me = { linked: false, password: true, address: "https://stem.example.test" };

test("a Mint without Stem shows nothing of it", () => {
  for (const body of [{ connected: false }, null, { connected: true }]) assert.equal(readStem(body), null);
  assert.equal(readStem({ connected: true, waiting: null, me, join: null })?.me?.password, true);
  const page = renderToStaticMarkup(<SignIn><p>Below</p></SignIn>);
  assert.ok(page.includes("Welcome back.") && page.includes("Below") && !page.includes("Stem"));
});

test("only Mint's own words come from the address", () => {
  assert.equal(stemTrouble(null), null);
  assert.match(stemTrouble("denied")!, /said no/);
  assert.equal(stemTrouble("<b>x</b>"), stemTrouble("failed"));
  assert.equal(stemTrouble("constructor"), stemTrouble("failed"));
  assert.equal(stemHref("/app/search?q=a&b"), "/api/auth/stem/sign-in?to=%2Fapp%2Fsearch%3Fq%3Da%26b");
});

test("the settings say which Stem, and what the row does", () => {
  const row = (linked: boolean) => renderToStaticMarkup(<StemRow me={{ ...me, linked }} row="" onChanged={async () => undefined} />);
  assert.match(row(false), /Connect with Stem.*stem\.example\.test/);
  assert.match(row(true), /Connected with Stem/);
});
