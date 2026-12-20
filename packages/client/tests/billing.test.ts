import assert from "node:assert/strict";
import test from "node:test";
import { membershipLine, offerFor, perksOf, planPoints, planWith, priceOf, timeLeft, yearSaves, type Billing, type Offer, type Plan } from "../src/billing";

const plan = (part: Partial<Plan>): Plan => ({ id: "p", name: "Plus", blurb: "", badge: "", points: [], quality: "best", perks: { mix: true }, month: 999, year: 9900, trialDays: 14, highlighted: false, ...part });
const offer = (part: Partial<Offer>): Offer => ({ code: "SPRING", title: "Half off", percent: 50, months: 3, plans: [], audience: "all", endsAt: null, ...part });

test("a price always says what comes after it", () => {
  assert.equal(priceOf(plan({}), "month", "usd").then, "Cancel any time");
  assert.equal(priceOf(plan({}), "month", "usd", { trial: true }).then, "14 days free, then $9.99 a month. Cancel any time");
  const deal = priceOf(plan({ trialDays: 0 }), "month", "usd", { offer: offer({}) });
  assert.deepEqual([deal.price, deal.before, deal.then], ["$5", "$9.99", "$5 for 3 months, then $9.99 a month. Cancel any time"]);
  assert.match(priceOf(plan({}), "year", "usd", { offer: offer({}), trial: true }).then, /^14 days free, then \$49\.50 a year\. That price is for the first year, then \$99 a year\./);
  assert.equal(priceOf(plan({ month: 0, year: null }), "month", "usd").then, "Free for as long as you like");
});

test("offers end when they say", () => {
  const now = Date.parse("2026-12-16T10:00:00Z");
  assert.equal(offerFor(plan({}), [offer({ percent: 20 }), offer({ endsAt: "2026-12-16T09:00:00Z" })], now)?.percent, 20);
  assert.equal(offerFor(plan({}), [offer({ plans: ["other"] }), offer({ audience: "stay" })], now), undefined);
  assert.equal(offerFor(plan({ month: 0 }), [offer({})], now), undefined);
  assert.equal(timeLeft("2026-12-18T14:30:00Z", now), "2 days 4 hours");
  assert.equal(timeLeft("2026-12-16T11:01:00Z", now), "1 hour 1 minute");
  assert.equal(timeLeft("2026-12-16T09:00:00Z", now), "");
});

test("plans are compared honestly", () => {
  assert.equal(yearSaves(plan({})), 17);
  assert.equal(yearSaves(plan({ year: 12000 })), 0);
  assert.deepEqual(planPoints(plan({ points: ["For two"] }), {}), ["Best sound, the original recording", "Mixes that blend song into song", "For two"]);
  const cheap = plan({ id: "a", month: 499, year: null, perks: {} }), dear = plan({ id: "b" });
  assert.equal(planWith([dear, cheap, plan({ id: "f", month: 0 })], "listen")?.id, "a");
  assert.equal(planWith([dear, cheap], "mix")?.id, "b");
});

test("what a plugin brings to a plan stands with the rest of it", () => {
  const all = plan({ perks: { mix: true, sing: true, garden: true, videos: true } }), garden = { id: "garden", name: "A garden that grows", pitch: "Every song is a seed." };
  assert.deepEqual(planPoints(all, { extra: [garden] }).slice(1), ["Mixes that blend song into song", "A garden that grows", "Music videos"]);
  assert.deepEqual(planPoints(all, { extra: [] }).slice(1), ["Mixes that blend song into song", "Music videos"]);
  // An older server says nothing about plugins, and has singing built in.
  assert.ok(planPoints(all, {}).includes("Turn the singer down and sing yourself"));
  assert.deepEqual(perksOf({ extra: [garden] }).map(({ id }) => id), ["downloads", "mix", "garden", "videos", "assistant"]);
});

test("a membership says when money moves", () => {
  const billing = (membership: Partial<NonNullable<Billing["membership"]>> | null, rest: Partial<Billing> = {}) => membershipLine({ currency: "usd", everything: false, locked: false,
    membership: membership && { plan: "p", name: "Plus", status: "active", gift: false, every: "month", cents: 999, endsAt: "2026-12-30T12:00:00Z", cancelling: false, ...membership }, ...rest } as Billing);
  assert.match(billing({ status: "trialing" }), /^Free until .*30.*, then \$9\.99 a month$/);
  assert.match(billing({ cancelling: true }), /^Ends on .*Nothing more is charged\.$/);
  assert.equal(billing({ gift: true, endsAt: null }), "A gift");
  assert.equal(billing({ status: "ended" }, { locked: true }), "Choose a plan to start listening");
  assert.equal(billing(null, { everything: true }), "Everything in Mint is included");
});
