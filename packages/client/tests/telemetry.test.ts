import assert from "node:assert/strict";
import { test } from "node:test";
import { createTelemetry, type TelemetryBody, type TelemetryEvent } from "../src/telemetry";

function reporter(accept: () => boolean) {
  const sent: TelemetryBody[] = [];
  let saved: TelemetryEvent[] = [];
  const make = () => createTelemetry({ app: "web", release: "r1", platform: "Test", load: () => saved, save: (events) => { saved = structuredClone(events); },
    send: async (body) => { if (!accept()) return false; sent.push(structuredClone(body)); return true; } });
  return { sent, make, saved: () => saved };
}

test("repeated errors become one event with the steps before it", async () => {
  const { sent, make } = reporter(() => true);
  const telemetry = make();
  telemetry.screen("home"); telemetry.screen("home"); telemetry.screen("station");
  for (let i = 0; i < 3; i++) telemetry.error(new TypeError("x is undefined"));
  await telemetry.flush();
  const errors = sent[0]!.events.filter((event) => event.type === "error");
  assert.equal(errors.length, 1);
  assert.equal(errors[0]!.count, 3);
  assert.deepEqual(errors[0]!.trail, ["screen:home", "screen:station"]);
  assert.equal(errors[0]!.where, "screen:station");
  assert.deepEqual(sent[0]!.events.flatMap((event) => event.type === "use" ? [[event.name, event.count]] : []), [["screen:home", 1], ["screen:station", 1]]);
});

test("unsent events survive a restart and go out once", async () => {
  let online = false;
  const { sent, make, saved } = reporter(() => online);
  const first = make();
  first.error(new Error("boom"), { kind: "crash" });
  await first.flush();
  assert.equal(sent.length, 0);
  assert.equal(saved().length, 1);
  online = true;
  const second = make();
  await second.flush(); await second.flush();
  assert.equal(sent.length, 1);
  assert.equal(saved().length, 0);
});

test("network noise is not reported", async () => {
  const { sent, make } = reporter(() => true);
  const telemetry = make();
  telemetry.error(new TypeError("Failed to fetch"));
  telemetry.error("ResizeObserver loop completed with undelivered notifications.");
  await telemetry.flush();
  assert.equal(sent.length, 0);
});

test("a crash from an earlier run keeps its own steps and is never taken for noise", async () => {
  const { sent, make } = reporter(() => true);
  const telemetry = make();
  telemetry.screen("home");
  telemetry.error("Native crash: aborted", { kind: "crash", where: "screen:album", details: "at run", before: ["screen:search", "screen:album"] });
  await telemetry.flush();
  const crash = sent[0]!.events.find((event) => event.type === "error")!;
  assert.deepEqual([crash.kind, crash.where, crash.trail, crash.stack], ["crash", "screen:album", ["screen:search", "screen:album"], "at run"]);
});
