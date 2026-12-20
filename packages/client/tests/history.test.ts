import assert from "node:assert/strict";
import { test } from "node:test";
import { dayLabel, playDays, playTime } from "../src/history";

const at = (month: number, date: number, hour = 12, year = 2026) => new Date(year, month - 1, date, hour);

test("days read as Today and Yesterday by the listener's calendar, then as a date", () => {
  const now = at(3, 1, 0);
  assert.equal(dayLabel(at(3, 1, 23), now), "Today");
  assert.equal(dayLabel(at(2, 28, 23), now), "Yesterday");
  assert.match(dayLabel(at(2, 27), now), /27/);
  assert.doesNotMatch(dayLabel(at(2, 27), now), /2026/);
  assert.match(dayLabel(at(12, 31, 12, 2025), now), /2025/);
});

test("plays are grouped by day and only back-to-back repeats are folded", () => {
  const plays = [["1", "a", at(3, 2, 9)], ["2", "a", at(3, 2, 8)], ["3", "b", at(3, 2, 7)], ["4", "a", at(3, 2, 6)], ["5", "a", at(3, 1)]] as const;
  const days = playDays(plays, ([id, trackId, when]) => ({ id, trackId, createdAt: when.toISOString() }), at(3, 2, 20));
  assert.deepEqual(days.map(({ label, rows }) => [label, rows.map(({ ids }) => ids)]), [["Today", [["1", "2"], ["3"], ["4"]]], ["Yesterday", [["5"]]]]);
  assert.match(playTime(days[0]!.rows[0]!.at, 2), / · 2 times$/);
});
