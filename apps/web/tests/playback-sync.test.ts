import assert from "node:assert/strict";
import test from "node:test";
import { deviceQueueEdit, isQueueCommand, shownPlaybackSeconds } from "../src/lib/account-playback";
import { createReportStore, createServerClock, judgeReport, SCRUB_FRESH_MS, seekHold, type SyncReportShape } from "../src/lib/playback-sync";

interface Report extends SyncReportShape { duration: number }

const report = (patch: Partial<Report>): Report => ({ id: "p", trackId: "t", playing: true, time: 0, scrubbing: false, reportedAt: 0, duration: 300, ...patch });

test("a scrub or seek hold ignores stale device reports until one lands near the target", () => {
  const hold = seekHold("t", 100, 1000);
  assert.equal(judgeReport(report({ time: 12, reportedAt: 1100 }), report({ time: 12.4, reportedAt: 1200 }), hold, 1200).accept, false);
  assert.equal(judgeReport(report({ time: 12, reportedAt: 1100 }), report({ time: 101, reportedAt: 1300 }), hold, 1300).accept, true);
  assert.equal(judgeReport(report({ time: 12, reportedAt: 1100 }), report({ time: 12.4, reportedAt: 1200, trackId: "other" }), hold, 1200).accept, true, "a track change is real");
  assert.equal(judgeReport(report({ time: 12, reportedAt: 1100 }), report({ time: 12.4, reportedAt: 9000 }), hold, 9000).accept, true, "a lost seek stops blocking");
  assert.equal(judgeReport(report({ reportedAt: 5000 }), report({ reportedAt: 4000 }), null, 6000).accept, false, "older reports lose to newer ones");
});

test("server clock estimate follows the least delayed sample", () => {
  const clock = createServerClock();
  for (const [delay, at] of [[300, 0], [40, 1000], [900, 2000]] as const) clock.observe(at + 7000 - delay, at);
  assert.equal(clock.offset(), 6960);
  assert.equal(clock.now(10_000), 16_960);
});

/** Deterministic pseudo-random numbers so a failing seed can be replayed. */
function random(seed: number) {
  let state = seed;
  return () => { state = (state * 1664525 + 1013904223) >>> 0; return state / 2 ** 32; };
}

interface Delivery { at: number; report: Report }

/**
 * A viewer device watching the playback device while someone drags the seek bar to 100s, with a skewed wall clock,
 * jittered and reordered delivery, a slow seek, and ordinary heartbeats that keep reporting the old position.
 */
function watch(seed: number, skew: number, dragger: "remote" | "self") {
  const rand = random(seed);
  const jitter = () => 20 + rand() * 280;
  const dragStart = 2000, release = 4000, seekLatency = 150 + rand() * 1300, applied = release + (dragger === "self" ? 0 : seekLatency);
  const position = (t: number) => t < applied ? 10 + t / 1000 : 100 + (t - applied) / 1000;
  const deliveries: Delivery[] = [];
  const emit = (at: number, patch: Partial<Report>) => deliveries.push({ at: at + jitter(), report: report({ reportedAt: at, ...patch }) });
  for (let t = 0; t < 9000; t += 700) emit(t, { time: position(t) });
  for (let t = dragStart; t <= release; t += 80) emit(t, { time: 10 + (t - dragStart) / (release - dragStart) * 90, scrubbing: true });
  emit(applied + 40, { time: position(applied + 40) });
  deliveries.sort((a, b) => a.at - b.at);

  const clock = createServerClock(), store = createReportStore<Report>();
  const samples: { t: number; shown: number; expected: number; truth: number }[] = [];
  let next = 0;
  for (let t = 0; t < 9000; t += 50) {
    while (next < deliveries.length && deliveries[next]!.at <= t) {
      const { at, report: arrived } = deliveries[next++]!;
      clock.observe(arrived.reportedAt, at + skew);
      store.ingest(arrived, false, at + skew, clock.now(at + skew));
    }
    const current = store.reports.get("p");
    if (!current) continue;
    const serverNow = clock.now(t + skew);
    const scrubbing = current.scrubbing && serverNow - current.reportedAt < SCRUB_FRESH_MS;
    const intended = t < release ? 10 + Math.max(0, t - dragStart) / (release - dragStart) * 90 : 100 + (t - release) / 1000;
    samples.push({ t, shown: shownPlaybackSeconds({ ...current, scrubbing }, serverNow), expected: intended, truth: position(t) });
  }
  return { samples, applied, release };
}

for (const dragger of ["remote", "self"] as const) {
  test(`a viewer never snaps back or drifts while ${dragger === "remote" ? "another device" : "the playback device"} scrubs`, () => {
    for (const skew of [0, 4300, -6500]) {
      for (let seed = 1; seed <= 25; seed++) {
        const { samples, applied, release } = watch(seed, skew, dragger);
        const label = `dragger=${dragger} skew=${skew} seed=${seed}`;
        for (const sample of samples) {
          // Before the first preview arrives the old position is the truth; afterwards the old trajectory is wrong.
          if (sample.t >= 2800 && sample.t < release) assert.ok(sample.shown >= 25, `${label} t=${sample.t} snapped back to ${sample.shown}`);
          if (sample.t >= release + 400) assert.ok(Math.abs(sample.shown - sample.expected) <= 3, `${label} t=${sample.t} shown ${sample.shown} expected ${sample.expected}`);
          if (sample.t >= Math.max(applied + 800, 800)) assert.ok(Math.abs(sample.shown - sample.truth) <= 1.5, `${label} t=${sample.t} shown ${sample.shown} vs device ${sample.truth}`);
        }
      }
    }
  });
}

test("without the clock estimate a skewed viewer is wrong, so the estimate is load-bearing", () => {
  const clockless = shownPlaybackSeconds(report({ time: 50, reportedAt: 10_000 }), 10_000 + 6500);
  assert.ok(Math.abs(clockless - 50) > 6);
  const clock = createServerClock();
  clock.observe(10_000, 10_000 - 6500 + 0);
  assert.ok(Math.abs(shownPlaybackSeconds(report({ time: 50, reportedAt: 10_000 }), clock.now(10_000 - 6500)) - 50) < 0.001);
});

test("the shown queue's commands become edits for the device that plays it", () => {
  const song = (n: number) => ({ id: `12345678-1234-4234-8234-00000000000${n}`, title: `Song ${n}`, type: "track" as const });
  const queue = { index: 4, total: 9, items: [4, 5, 6].map((position) => ({ position, track: song(position) })) };
  assert.deepEqual(deviceQueueEdit({ action: "skip", queueId: "6" }, queue), { action: "play", index: 6, trackId: song(6).id });
  assert.deepEqual(deviceQueueEdit({ action: "move", queueId: "6", before: "5" }, queue), { action: "move", index: 6, trackId: song(6).id, before: 5 });
  assert.equal(deviceQueueEdit({ action: "remove", queueId: "7" }, queue), null, "a row that is gone changes nothing");
  assert.deepEqual(deviceQueueEdit({ action: "next-in-queue", item: song(1) }, null), { action: "append", trackId: song(1).id, next: true });
  assert.equal(deviceQueueEdit({ action: "add-to-queue", item: { id: "al_x", title: "Album", type: "album" } }, queue), null);
  assert.equal(isQueueCommand({ action: "play", item: song(1) }), false, "a song from elsewhere plays here");
  assert.equal(isQueueCommand({ action: "play", item: { ...song(5), queueId: "5" } }), true);
});
