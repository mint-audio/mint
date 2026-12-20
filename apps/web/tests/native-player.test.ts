import assert from "node:assert/strict";
import test from "node:test";
import { randomUUID } from "node:crypto";
import { BrowserDSP } from "../src/lib/browser-dsp";
import { loadCollection, shuffled } from "../src/lib/browser-catalog";
import { chooseAccountPlayback } from "../src/lib/account-playback";
import { CastElement } from "../src/lib/cast";
import { NativePlayer, playbackMessage } from "../src/lib/native-player";
import { defaultDsp, playerStateSchema, type PlayerItem } from "../src/lib/player-protocol";
import { camelotCompatibility, normalizationGain, smartTransition } from "../src/lib/smart-fades";
import { playerAnalysisSchema } from "../src/lib/player-analysis";
import { analysisSchema } from "@mint/core/analysis";
import React, { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { PlaybackControls, tabTitle } from "../src/components/app/player-controls";
import { samePlayer } from "../src/components/app/player";
import { QueueContents } from "../src/components/app/player-panels";
import { ToastProvider } from "../src/components/ui/toast";
import type { SingCopy } from "@mint/client/sing";
import type { PlayerState } from "../src/lib/player-protocol";

test("playback controls and queue communicate their current state", () => {
  const [track, next] = tracks(2).map((item, index) => ({ ...item, queueId: `entry-${index}` }));
  const state: PlayerState = { playing: true, track: track!, time: 0, duration: 90_000, volume: 100,
    shuffle: false, repeat: 2, queue: [track!, next!], queueOffset: 0, queueTotal: 3 };
  const controls = renderToStaticMarkup(createElement(PlaybackControls, { state, ready: true, command: () => undefined, expanded: true }));
  assert.match(controls, /aria-label="Repeat all"[^>]*aria-pressed="true"/);
  // The test runner uses the classic JSX transform for components compiled by Next.
  const previousReact = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try {
    const queue = renderToStaticMarkup(createElement(ToastProvider, null, createElement(QueueContents, { state, command: () => undefined })));
    assert.match(queue, /Next in queue.*2 songs/);
    assert.match(queue, /Showing the next 1 of 2 songs/);
    assert.match(queue, /aria-label="Play Song 2"/);
    assert.equal((queue.match(/aria-label="Play Song 2"/g) ?? []).length, 1);
    assert.match(queue, /aria-label="Remove Song 2 from queue"/);
    const partial = renderToStaticMarkup(createElement(ToastProvider, null, createElement(QueueContents, { state: { ...state, queue: [track!] }, command: () => undefined })));
    assert.match(partial, /More songs are in your queue/);
    assert.doesNotMatch(partial, /Your queue is empty/);
  } finally {
    if (previousReact) Object.defineProperty(globalThis, "React", previousReact);
    else Reflect.deleteProperty(globalThis, "React");
  }
});

test("pages draw again when anything but the position of a song changes", async () => {
  const { engine, elements } = setup();
  await engine.execute({ action: "items", items: tracks(3) });
  const before = engine.getState();
  elements[0].currentTime = 12;
  assert.notEqual(engine.getState().queue, before.queue);
  assert.equal(engine.getState().time, 12_000);
  assert.ok(samePlayer(before, engine.getState()));
  const changes = [{ action: "pause" }, { action: "resume" }, { action: "volume", value: 40 }, { action: "shuffle" }, { action: "repeat" }, { action: "add-to-queue", item: tracks(4)[3]! }, { action: "next" }, { action: "sleep", value: 15 }, { action: "speed", value: 1.5 }] as const;
  for (const change of changes) {
    const old = engine.getState();
    await engine.execute(change);
    assert.ok(!samePlayer(old, engine.getState()), change.action);
  }
  engine.dispose();
});

function audioFixture(): HTMLAudioElement {
  const element = new EventTarget() as HTMLAudioElement;
  let url = "", paused = true;
  Object.defineProperties(element, {
    src: { get: () => url, set: (value: string) => { url = value; element.currentTime = 0; paused = true; } },
    paused: { get: () => paused }, currentTime: { value: 0, writable: true }, duration: { value: 90, writable: true },
    volume: { value: 1, writable: true }, preload: { value: "metadata", writable: true }, readyState: { value: 4, writable: true },
  });
  element.getAttribute = (name) => name === "src" ? url || null : null;
  element.removeAttribute = () => { url = ""; element.currentTime = 0; };
  element.load = () => {};
  element.play = async () => { paused = false; element.dispatchEvent(new Event("playing")); };
  element.pause = () => { paused = true; element.dispatchEvent(new Event("pause")); };
  return element;
}
class MemoryStorage implements Storage {
  private values = new Map<string, string>();
  get length() { return this.values.size; }
  key(index: number) { return [...this.values.keys()][index] ?? null; }
  clear() { this.values.clear(); }
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}
function tracks(count: number): PlayerItem[] {
  return Array.from({ length: count }, (_, i) => ({
    id: `00000000-0000-4000-8000-${String(i + 1).padStart(12, "0")}`, title: `Song ${i + 1}`,
    artist: "Mint Test", album: "Original fixtures", type: "track", duration: 90_000, albumId: "al_fixture",
  }));
}
type FixtureQueue = { rows: PlayerItem[]; order: string[]; shuffle: boolean; revision: number };
const serverQueues = new WeakMap<Storage, Map<string, FixtureQueue>>();
function setup(rows = tracks(4), storage = new MemoryStorage(), memberId = "member-one", fetcher?: typeof fetch, source?: (track: PlayerItem) => Promise<string>, analysis?: () => Promise<null>, sing?: (id: string) => Promise<{ state: SingCopy }>) {
  const elements = [audioFixture(), audioFixture()] as const;
  const requests: number[] = [], errors: string[] = [], quiet: string[] = [];
  const load: typeof fetch = fetcher ?? (async (input, init) => {
    assert.equal(init?.cache, "no-store"); assert.equal(init?.credentials, "same-origin");
    const url = new URL(String(input), "http://mint.test");
    if (url.pathname.startsWith("/api/player/queue")) {
      let sessions = serverQueues.get(storage);
      if (!sessions) { sessions = new Map(); serverQueues.set(storage, sessions); }
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      let id = url.pathname.split("/")[4], position = Number(url.searchParams.get("position")) || 0;
      if (!id) {
        id = randomUUID();
        const entries = rows.map((track) => ({ ...track, queueId: randomUUID() }));
        const queue = { rows: body.shuffle ? shuffled(entries) : entries, order: entries.map((item) => item.queueId), shuffle: Boolean(body.shuffle), revision: 1 };
        sessions.set(id, queue); requests.push(-1);
        position = body.trackId ? queue.rows.findIndex((track) => track.id === body.trackId) : 0;
      }
      const queue = sessions.get(id)!;
      let cleared: string | undefined;
      if (body?.edit) {
        const current = queue.rows.find((track) => track.queueId === body.currentId)!;
        const index = queue.rows.indexOf(current), edit = body.edit;
        if (edit.action === "shuffle") {
          queue.shuffle = edit.enabled;
          queue.rows = edit.enabled ? [...queue.rows.slice(0, index + 1), ...shuffled(queue.rows.slice(index + 1))]
            : queue.rows.slice().sort((a, b) => queue.order.indexOf(a.queueId!) - queue.order.indexOf(b.queueId!));
        } else if (edit.action === "remove") queue.rows = queue.rows.filter((item) => item.queueId !== edit.entryId);
        else if (edit.action === "clear") { cleared = randomUUID(); sessions.set(cleared, { ...queue, rows: queue.rows.slice(index + 1) }); queue.rows = queue.rows.slice(0, index + 1); }
        else if (edit.action === "restore") queue.rows.push(...sessions.get(edit.from)!.rows);
        else if (edit.action === "append" || edit.action === "append-collection") {
          const ids = edit.action === "append" ? edit.trackIds : rows.map((item) => item.id);
          const entries = ids.map((id: string) => ({ ...rows.find((item) => item.id === id)!, queueId: randomUUID() }));
          queue.rows.splice(edit.next ? index + 1 : queue.rows.length, 0, ...entries); queue.order.push(...entries.map((item: PlayerItem) => item.queueId!));
        } else if (edit.action === "move") {
          const from = queue.rows.findIndex((item) => item.queueId === edit.entryId), to = queue.rows.findIndex((item) => item.queueId === edit.before);
          if (from <= index || to <= index) return Response.json({ error: "Only upcoming songs can be moved." }, { status: 400 });
          if (from !== to) { const target = queue.rows[to]!, [entry] = queue.rows.splice(from, 1); queue.rows.splice(queue.rows.indexOf(target) + (edit.after ? 1 : 0), 0, entry!); }
        }
        position = Math.max(0, queue.rows.indexOf(current) >= 0 ? queue.rows.indexOf(current) : Math.min(index, queue.rows.length - 1));
        queue.revision++;
      } else if (init?.method === "GET") requests.push(position);
      const offset = Math.max(0, position - 20);
      return Response.json({ context: { id, revision: queue.revision, total: queue.rows.length, offset, position, shuffle: queue.shuffle }, items: queue.rows.slice(offset, offset + 100), cleared });
    }
    const start = Number(url.searchParams.get("start")), size = Number(url.searchParams.get("size"));
    requests.push(start);
    return Response.json({ items: rows.slice(start, start + size), start, total: rows.length });
  });
  const engine = new NativePlayer({
    memberId, elements: [elements[0], elements[1]], storage, fetcher: load, source,
    update: (state) => { assert.equal(playerStateSchema.safeParse(state).success, true); }, error: (message) => errors.push(message),
    quiet: (error) => quiet.push(error instanceof Error ? error.message : String(error)),
    analysis, sing,
  });
  return { engine, elements, storage, requests, errors, quiet };
}
const library = { action: "collection", collection: { kind: "library" }, shuffle: false } as const;

test("manual Next retries a cancelled boundary preload without changing the selected context", { timeout: 5000 }, async () => {
  const rows = tracks(220).map((track) => ({ ...track, queueId: randomUUID() })), id = randomUUID();
  let reads = 0, started!: () => void;
  const preloading = new Promise<void>((resolve) => { started = resolve; });
  const fetcher: typeof fetch = async (input, init) => {
    const url = new URL(String(input), "http://mint.test"), position = Number(url.searchParams.get("position")) || 0;
    if (init?.method === "GET" && ++reads === 1) {
      return new Promise<Response>((_resolve, reject) => {
        init.signal!.addEventListener("abort", () => reject(new DOMException("Cancelled preload", "AbortError")), { once: true });
        started();
      });
    }
    const offset = Math.max(0, position - 20);
    return Response.json({ context: { id, revision: 1, total: rows.length, offset, position, shuffle: false }, items: rows.slice(offset, offset + 100) });
  };
  const { engine, elements, errors } = setup(rows, new MemoryStorage(), "member-one", fetcher);
  try {
    await engine.execute(library);
    for (let i = 0; i < 99; i++) await engine.execute({ action: "next" });
    elements[0].currentTime = 80; elements[0].dispatchEvent(new Event("timeupdate"));
    await preloading;
    await engine.execute({ action: "next" });
    assert.equal(engine.getState().track!.id, rows[100]!.id);
    assert.equal(engine.getState().queueTotal, 220); assert.equal(reads, 2);
    assert.deepEqual(errors, []);
  } finally { engine.dispose(); }
});

test("appending a large collection never downloads its complete metadata into the browser", async () => {
  const { engine, requests } = setup(tracks(6010));
  try {
    await engine.execute(library);
    await engine.execute({ action: "next-in-queue", item: { id: "ar_fixture", type: "artist", title: "Mint Test" } });
    assert.equal(engine.getState().queueTotal, 12020);
    assert.equal(engine.getState().queue.length, 100);
    assert.deepEqual(requests, [-1]);
  } finally { engine.dispose(); }
});

test("native queue starts with one bounded page and preserves selection beyond page one", async () => {
  const rows = tracks(17_020), { engine, requests, elements } = setup(rows);
  try {
    await engine.execute({ ...library, id: rows[1100]!.id });
    const state = engine.getState();
    assert.deepEqual(requests, [-1]);
    assert.equal(state.queueTotal, 17_020); assert.ok(state.queue.length <= 100);
    assert.equal(state.queueOffset, 1080); assert.equal(state.track!.id, rows[1100]!.id);
    assert.equal(elements[0].src, `/api/player/audio/${rows[1100]!.id}`);
    assert.equal(state.playing, true);
    await engine.execute({ action: "previous" });
    assert.equal(engine.getState().track!.id, rows[1099]!.id);
  } finally { engine.dispose(); }
});

test("shuffle is reversible, unique, and preserves the currently playing item", async () => {
  const { engine } = setup(tracks(620));
  try {
    await engine.execute(library);
    const initial = engine.getState().queue.map((track) => track.queueId);
    const current = engine.getState().track!.queueId;
    await engine.execute({ action: "shuffle" });
    assert.equal(engine.getState().track!.queueId, current);
    assert.equal(new Set(engine.getState().queue.map((track) => track.queueId)).size, 100);
    assert.equal(engine.getState().queueTotal, 620);
    await engine.execute({ action: "shuffle" });
    assert.deepEqual(engine.getState().queue.map((track) => track.queueId), initial);
    assert.deepEqual(shuffled([1, 2, 3, 4], () => 0), [2, 3, 4, 1]);
  } finally { engine.dispose(); }
});

test("Mix it reorders the coming songs without touching the one playing, and shuffle off brings them back", async () => {
  const rows = tracks(4), asked: { path: string; body: { ids?: string[]; shuffleMode?: string; edit?: unknown } }[] = [];
  const fetcher: typeof fetch = async (input, init) => {
    const body = JSON.parse(String(init!.body)) as typeof asked[number]["body"];
    asked.push({ path: String(input), body });
    if (body.ids) return Response.json({ ids: [body.ids[0], ...body.ids.slice(1).reverse()] });
    const items = rows.map((track) => ({ ...track, queueId: randomUUID() }));
    return Response.json({ context: { id: "00000000-0000-4000-8000-00000000000a", revision: 1, total: 4, offset: 0, position: 0, shuffle: true }, items });
  };
  const { engine, elements } = setup(rows, new MemoryStorage(), "member-one", fetcher);
  const order = () => engine.getState().queue.map((track) => track.title);
  try {
    await engine.execute({ action: "items", items: rows });
    elements[0].currentTime = 12;
    await engine.execute({ action: "mix" });
    assert.deepEqual(order(), ["Song 1", "Song 4", "Song 3", "Song 2"]);
    assert.equal(elements[0].currentTime, 12); assert.equal(engine.getState().playing, true);
    await engine.execute({ action: "shuffle" });
    assert.deepEqual(order(), ["Song 1", "Song 2", "Song 3", "Song 4"]);
    await engine.execute({ ...library, shuffle: true, mix: true });
    assert.equal(asked.at(-1)!.body.shuffleMode, "mix");
    await engine.execute({ action: "mix" });
    assert.deepEqual(asked.at(-1)!.body.edit, { action: "shuffle", enabled: true, mode: "mix" });
  } finally { engine.dispose(); }
});

test("the chosen speed goes with every song and is remembered, but a Jam keeps its own", async () => {
  const storage = new MemoryStorage(), { engine } = setup(undefined, storage);
  await engine.execute({ action: "items", items: tracks(2) });
  await engine.execute({ action: "speed", value: 1.5 });
  assert.equal(engine.output.playbackRate, 1.5);
  await engine.execute({ action: "next" });
  assert.equal(engine.output.defaultPlaybackRate, 1.5);
  engine.dispose();
  const again = setup(undefined, storage);
  assert.equal(again.engine.getState().speed, 1.5);
  await again.engine.execute({ action: "items", items: tracks(2), shared: true });
  assert.equal(again.engine.output.playbackRate, 1);
  again.engine.dispose();
});

test("queue moves/removal/clear never restart the current track and duplicate additions have unique identities", async () => {
  const rows = tracks(4), { engine, elements } = setup(rows);
  try {
    await engine.execute(library);
    elements[0].currentTime = 12;
    const original = engine.getState().queue;
    await engine.execute({ action: "move", queueId: original[3]!.queueId!, before: original[1]!.queueId! });
    assert.deepEqual(engine.getState().queue.map((track) => track.id), [rows[0]!.id, rows[3]!.id, rows[1]!.id, rows[2]!.id]);
    await assert.rejects(engine.execute({ action: "move", queueId: original[0]!.queueId!, before: original[1]!.queueId! }), /upcoming/);
    await engine.execute({ action: "move", queueId: original[1]!.queueId!, before: original[1]!.queueId! });
    await engine.execute({ action: "next-in-queue", item: rows[0]! });
    assert.equal(engine.getState().queueTotal, 5);
    assert.equal(engine.getState().queue[1]!.id, rows[0]!.id);
    assert.notEqual(engine.getState().queue[1]!.queueId, original[0]!.queueId);
    await engine.execute({ action: "remove", queueId: original[1]!.queueId! });
    assert.equal(engine.getState().time, 12_000); assert.equal(engine.getState().playing, true);
    await engine.execute({ action: "clear" });
    assert.equal(engine.getState().queueTotal, 1); assert.equal(elements[0].currentTime, 12);
  } finally { engine.dispose(); }
});

test("a replaced queue can be taken up again where it was, but not after a stray tap on the way", async (context) => {
  const rows = tracks(4);
  for (const command of [library, { action: "items", items: rows } as const]) {
    let now = 1_000_000;
    context.mock.method(Date, "now", () => now);
    const { engine, elements } = setup(rows);
    const current = () => engine.getState().track;
    try {
      await engine.execute(command);
      assert.equal(engine.getState().earlier, undefined);
      await engine.execute({ action: "next" });
      elements.find((element) => element.getAttribute("src"))!.currentTime = 12;
      const held = current()!;
      now += 60_000;
      await engine.execute({ action: "items", items: rows.slice(2) });
      now += 5_000;
      await engine.execute({ action: "items", items: rows.slice(3) });
      assert.equal(engine.getState().earlier?.queueId, held.queueId);
      await engine.execute({ action: "back" });
      assert.equal(current()?.queueId, held.queueId);
      assert.equal(engine.getState().time, 12_000); assert.equal(engine.getState().playing, true);
      assert.equal(engine.getState().queueTotal, 4);
      assert.equal(engine.getState().earlier, undefined);
      await assert.rejects(engine.execute({ action: "back" }), /any more/);
      // A Jam's songs never become a queue to go back to.
      now += 60_000;
      for (let i = 0; i < 2; i++) { await engine.execute({ action: "items", items: rows.slice(i), position: 0, shared: true }); now += 60_000; }
      await engine.execute({ action: "items", items: [] });
      assert.equal(engine.getState().earlier?.queueId, held.queueId);
      await engine.execute({ action: "back" });
      assert.equal(current()?.queueId, held.queueId);
      assert.equal(engine.getState().earlier, undefined);
    } finally { engine.dispose(); context.mock.restoreAll(); }
  }
});

test("a cleared queue comes back in order, until something else plays", async () => {
  const rows = tracks(4);
  for (const command of [library, { action: "items", items: rows } as const]) {
    const { engine } = setup(rows);
    try {
      await engine.execute(command);
      const [first, second, third, last] = engine.getState().queue.map((track) => track.queueId!);
      await engine.execute({ action: "move", queueId: second!, before: last!, after: true });
      await engine.execute({ action: "clear" });
      assert.equal(engine.getState().queueTotal, 1);
      await engine.execute({ action: "restore" });
      assert.deepEqual(engine.getState().queue.map((track) => track.queueId), [first, third, last, second]);
      await assert.rejects(engine.execute({ action: "restore" }), /brought back/);
      await engine.execute({ action: "clear" });
      await engine.execute(command);
      await assert.rejects(engine.execute({ action: "restore" }), /brought back/);
    } finally { engine.dispose(); }
  }
});

test("removing the current song selects its successor; removing the final song stops playback", async () => {
  const { engine } = setup(tracks(2));
  try {
    await engine.execute(library);
    await engine.execute({ action: "remove", queueId: engine.getState().track!.queueId! });
    assert.equal(engine.getState().track!.title, "Song 2"); assert.equal(engine.getState().playing, true);
    await engine.execute({ action: "remove", queueId: engine.getState().track!.queueId! });
    assert.equal(engine.getState().track, null); assert.equal(engine.getState().playing, false);
  } finally { engine.dispose(); }
});

test("explicit device queues preserve duplicate occurrences, positions and paused state, including empty queues", async () => {
  const { engine, elements } = setup();
  try {
    const [one, two] = tracks(2);
    await engine.execute({ action: "items", items: [one!, two!, one!], index: 2, position: 15_000, paused: true });
    assert.equal(engine.getState().queueTotal, 3); assert.equal(engine.getState().time, 15_000);
    assert.equal(engine.getState().playing, false); assert.equal(new Set(engine.getState().queue.map((track) => track.queueId)).size, 3);
    await engine.execute({ action: "resume" }); assert.equal(engine.getState().playing, true);
    await engine.execute({ action: "items", items: [] });
    assert.equal(engine.getState().track, null); assert.equal(engine.getState().queueTotal, 0);
    assert.ok(elements.every((element) => element.paused && !element.getAttribute("src")));
  } finally { engine.dispose(); }
});

test("fades-off playback promotes its preloaded deck at the song boundary without reloading it", async () => {
  const { engine, elements } = setup(tracks(2));
  try {
    await engine.execute(library);
    await engine.execute({ action: "seek", value: 80_000 }); elements[0].dispatchEvent(new Event("timeupdate"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    const prepared = elements[1].src;
    assert.ok(prepared.endsWith(tracks(2)[1]!.id));
    elements[0].dispatchEvent(new Event("ended"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(elements[1].src, prepared); assert.equal(elements[1].paused, false);
    assert.equal(elements[0].getAttribute("src"), null);
    assert.equal(engine.getState().track!.id, tracks(2)[1]!.id);
    elements[1].dispatchEvent(new Event("error"));
    assert.equal(engine.getState().time, 0, "a song that breaks at once doesn't take over the last song's position");
  } finally { engine.dispose(); }
});

test("repeat-one replays an ended song; repeat-all wraps; previous restarts after three seconds", async () => {
  const { engine, elements } = setup(tracks(2));
  try {
    await engine.execute(library);
    elements[0].currentTime = 8;
    await engine.execute({ action: "previous" });
    assert.equal(engine.getState().time, 0); assert.equal(engine.getState().track!.title, "Song 1");
    await engine.execute({ action: "repeat" });
    elements[0].dispatchEvent(new Event("ended"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(engine.getState().track!.title, "Song 1");
    await engine.execute({ action: "repeat" }); await engine.execute({ action: "next" }); await engine.execute({ action: "next" });
    assert.equal(engine.getState().track!.title, "Song 1");
  } finally { engine.dispose(); }
});

test("Previous restarts a restored song after three seconds without autoplay or fetching its queue", async () => {
  const rows = tracks(220), original = setup(rows);
  await original.engine.execute({ ...library, id: rows[120]!.id });
  original.elements[0].currentTime = 14;
  original.engine.dispose();
  const restored = setup(rows, original.storage);
  try {
    const occurrence = restored.engine.getState().track!.queueId;
    await restored.engine.execute({ action: "previous" });
    assert.equal(restored.engine.getState().track!.queueId, occurrence);
    assert.equal(restored.engine.getState().time, 0);
    assert.equal(restored.engine.getState().playing, false);
    assert.deepEqual(restored.requests, []);
    assert.ok(restored.elements.every((element) => !element.src && element.paused));
    await restored.engine.execute({ action: "resume" });
    assert.equal(restored.engine.getState().track!.queueId, occurrence);
    assert.equal(restored.engine.getState().time, 0);
    assert.equal(restored.engine.getState().playing, true);
  } finally { restored.engine.dispose(); }
});

test("Previous near the start of a restored song revalidates the window and selects the preceding audio", async () => {
  const rows = tracks(220), original = setup(rows);
  await original.engine.execute({ ...library, id: rows[120]!.id });
  original.elements[0].currentTime = 2;
  original.engine.dispose();
  const restored = setup(rows, original.storage);
  try {
    await restored.engine.execute({ action: "previous" });
    assert.deepEqual(restored.requests, [119]);
    assert.equal(restored.engine.getState().track!.id, rows[119]!.id);
    assert.equal(restored.elements[0].src, `/api/player/audio/${rows[119]!.id}`);
    assert.equal(restored.engine.getState().time, 0);
    assert.equal(restored.engine.getState().playing, true);
  } finally { restored.engine.dispose(); }
});

test("Previous wraps repeat-all through a bounded tail window and Next returns to the first occurrence", async () => {
  const rows = tracks(620), { engine, elements, requests } = setup(rows);
  try {
    await engine.execute(library);
    const first = engine.getState().track!.queueId;
    await engine.execute({ action: "repeat" });
    await engine.execute({ action: "repeat" });
    elements[0].currentTime = 8;
    await engine.execute({ action: "previous" });
    assert.equal(engine.getState().track!.queueId, first, "restart takes precedence over wrapping");
    assert.equal(engine.getState().time, 0);
    await engine.execute({ action: "previous" });
    assert.equal(engine.getState().track!.id, rows.at(-1)!.id);
    assert.equal(engine.getState().queueTotal, 620);
    assert.equal(engine.getState().queueOffset, 599);
    assert.ok(engine.getState().queue.length <= 100);
    assert.equal(engine.getState().playing, true);
    assert.deepEqual(requests, [-1, 619]);
    await engine.execute({ action: "next" });
    assert.equal(engine.getState().track!.queueId, first);
    assert.deepEqual(requests, [-1, 619, 0]);
  } finally { engine.dispose(); }
});

test("Previous wraps local repeat-all queues by occurrence, including duplicate songs", async () => {
  const rows = tracks(2), { engine } = setup(rows);
  try {
    await engine.execute({ action: "items", items: [rows[0]!, rows[1]!, rows[0]!], repeat: 2 });
    const first = engine.getState().track!.queueId, last = engine.getState().queue.at(-1)!.queueId;
    await engine.execute({ action: "previous" });
    assert.equal(engine.getState().track!.queueId, last);
    assert.notEqual(engine.getState().track!.queueId, first);
    await engine.execute({ action: "previous" });
    assert.equal(engine.getState().track!.id, rows[1]!.id);
    for (const repeat of [0, 1]) {
      await engine.execute({ action: "items", items: rows, repeat });
      const occurrence = engine.getState().track!.queueId;
      await engine.execute({ action: "previous" });
      assert.equal(engine.getState().track!.queueId, occurrence, "repeat-off and repeat-one never wrap backward");
    }
  } finally { engine.dispose(); }
});

test("a slow Previous wrap cannot replace a newer selection, and conflicting queue revisions fail explicitly", { timeout: 5000 }, async () => {
  for (const conflict of [false, true]) {
    const rows = tracks(220).map((track) => ({ ...track, queueId: randomUUID() })), id = randomUUID();
    let started!: () => void, release!: () => void;
    const loading = new Promise<void>((resolve) => { started = resolve; });
    const fetcher: typeof fetch = async (input) => {
      const position = Number(new URL(String(input), "http://mint.test").searchParams.get("position")) || 0;
      if (position === rows.length - 1) {
        started();
        if (!conflict) await new Promise<void>((resolve) => { release = resolve; });
      }
      const offset = Math.max(0, position - 20);
      return Response.json({ context: { id, revision: position > 0 && conflict ? 2 : 1, total: rows.length, offset, position, shuffle: false },
        items: rows.slice(offset, offset + 100) });
    };
    const { engine, elements } = setup(rows, new MemoryStorage(), "member-one", fetcher);
    try {
      await engine.execute(library);
      await engine.execute({ action: "repeat" });
      await engine.execute({ action: "repeat" });
      const first = engine.getState().track!.queueId;
      const previous = engine.execute({ action: "previous" });
      if (conflict) {
        await assert.rejects(previous, /changed on another device/);
        assert.equal(engine.getState().track!.queueId, first);
      } else {
        await loading;
        await engine.execute({ action: "items", items: [rows[1]!], paused: true });
        release();
        await assert.rejects(previous, { name: "AbortError" });
        assert.equal(engine.getState().track!.id, rows[1]!.id);
        assert.equal(engine.getState().queueTotal, 1);
        assert.equal(engine.getState().playing, false);
      }
      assert.equal(elements[0].src, `/api/player/audio/${engine.getState().track!.id}`);
    } finally { engine.dispose(); }
  }
});

test("member-scoped queues restore paused with their position and cannot leak to a different account", async () => {
  const original = setup();
  await original.engine.execute({ ...library, shuffle: true });
  original.elements[0].currentTime = 14;
  const expected = original.engine.getState().track!.id;
  original.engine.dispose();
  const restored = setup(tracks(4), original.storage), other = setup(tracks(4), original.storage, "member-two");
  try {
    assert.equal(restored.engine.getState().track!.id, expected);
    assert.equal(restored.engine.getState().track!.thumb, `/api/artwork/${expected}`, "saved queues keep same-origin artwork without requiring reselection");
    assert.equal(restored.engine.getState().time, 14_000); assert.equal(restored.engine.getState().playing, false);
    assert.equal(other.engine.getState().track, null);
    await restored.engine.execute({ action: "toggle" });
    assert.equal(restored.engine.getState().playing, true); assert.equal(restored.elements[0].currentTime, 14);
  } finally { restored.engine.dispose(); other.engine.dispose(); }
});

test("malformed storage and storage quota failures are reported without breaking ordinary playback", async () => {
  const storage = new MemoryStorage();
  storage.setItem("mint:player:v3:member-one", "{invalid");
  const fixture = setup(tracks(2), storage);
  try {
    assert.equal(fixture.quiet.length, 1);
    storage.setItem = () => { throw new Error("Quota exceeded"); };
    await fixture.engine.execute(library);
    assert.equal(fixture.engine.getState().playing, true);
    fixture.engine.persist(); fixture.engine.persist();
    assert.deepEqual(fixture.quiet.slice(1), ["Quota exceeded"], "repeated failures are reported once");
    assert.deepEqual(fixture.errors, []);
  } finally { fixture.engine.dispose(); }
});

test("saved processing settings do not prevent standard playback when Web Audio becomes unavailable", async () => {
  const fixture = setup();
  await fixture.engine.execute(library);
  fixture.engine.dispose();
  const key = "mint:player:v3:member-one";
  const saved = JSON.parse(fixture.storage.getItem(key)!);
  saved.dsp = { ...defaultDsp, enabled: true, crossfade: 4 };
  fixture.storage.setItem(key, JSON.stringify(saved));
  const restored = setup(tracks(4), fixture.storage);
  try {
    assert.deepEqual(restored.engine.getState().dsp, defaultDsp);
    assert.match(restored.quiet[0]!, /sound settings are not supported/); assert.deepEqual(restored.errors, []);
    await restored.engine.execute({ action: "toggle" });
    assert.equal(restored.engine.getState().playing, true);
  } finally { restored.engine.dispose(); }
});

test("new selections cancel pending work, and pause prevents a slow selection from starting later", async () => {
  let release: (() => void) | undefined;
  const rows = tracks(2);
  const fixture = setup(rows, new MemoryStorage(), "member-one", async (_input, init) => {
    await new Promise<void>((resolve, reject) => {
      release = resolve; init!.signal!.addEventListener("abort", () => reject(init!.signal!.reason), { once: true });
    });
    return Response.json({ items: rows, start: 0, total: 2 });
  });
  try {
    const pending = fixture.engine.execute(library);
    fixture.engine.pause();
    release!();
    await assert.rejects(pending, { name: "AbortError" });
    assert.equal(fixture.engine.getState().track, null); assert.equal(fixture.engine.getState().playing, false);
  } finally { fixture.engine.dispose(); }
});

test("catalog errors, changing pages, invalid IDs and incomplete pages fail explicitly", async () => {
  const cases: Array<{ body: unknown; status?: number; message: RegExp }> = [
    { body: { error: "Membership revoked" }, status: 401, message: /Membership revoked/ },
    { body: { items: [], total: 3, start: 0 }, message: /library changed/ },
    { body: { items: tracks(1), total: 1, start: 1 }, message: /library changed/ },
    { body: { items: [{ ...tracks(1)[0], id: "/etc/private" }], total: 1, start: 0 }, message: /invalid/ },
  ];
  for (const sample of cases) await assert.rejects(loadCollection({ kind: "library" }, new AbortController().signal,
    async () => Response.json(sample.body, { status: sample.status ?? 200 })), sample.message);
});

test("access revocation clears both media sources, stops buffered audio and reports the reason", async () => {
  const { engine, elements, errors } = setup();
  try {
    await engine.execute(library);
    engine.revoke("Membership revoked");
    assert.equal(engine.getState().playing, false);
    assert.ok(elements.every((element) => !element.src && element.paused));
    assert.equal(errors.at(-1), "Membership revoked");
  } finally { engine.dispose(); }
});

class ParamFixture {
  value = 0;
  curves: Float32Array[] = [];
  setTargetAtTime(value: number) { this.value = value; }
  setValueAtTime(value: number) { this.value = value; }
  cancelScheduledValues() {}
  setValueCurveAtTime(curve: Float32Array) { this.curves.push(curve); }
}
class NodeFixture {
  gain = new ParamFixture(); frequency = new ParamFixture(); Q = new ParamFixture();
  threshold = new ParamFixture(); ratio = new ParamFixture(); knee = new ParamFixture();
  attack = new ParamFixture(); release = new ParamFixture(); type = "";
  connect() {}
}
class ContextFixture {
  currentTime = 0; sampleRate = 48000; state = "running"; destination = new NodeFixture();
  nodes: NodeFixture[] = [];
  constructor() { contexts.push(this); }
  createGain() { const node = new NodeFixture(); this.nodes.push(node); return node; }
  createBiquadFilter() { const node = new NodeFixture(); this.nodes.push(node); return node; }
  createDynamicsCompressor() { const node = new NodeFixture(); this.nodes.push(node); return node; }
  createMediaElementSource() { return new NodeFixture(); }
  async close() {}
  async resume() { this.state = "running"; }
}
const contexts: ContextFixture[] = [];

test("without fades the next song starts as the last one's sound runs out, once, and a pause prevents it", async () => {
  const { engine, elements } = setup(tracks(3));
  const ends = async (element: HTMLAudioElement) => {
    element.currentTime = 80; element.dispatchEvent(new Event("timeupdate"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    element.currentTime = 89.9; element.dispatchEvent(new Event("timeupdate"));
  };
  try {
    await engine.execute(library);
    await ends(elements[0]);
    engine.pause();
    await new Promise((resolve) => setTimeout(resolve, 120));
    assert.equal(engine.getState().track!.title, "Song 1");
    assert.equal(elements[1].paused, true);
    await engine.execute({ action: "resume" });
    await ends(elements[0]);
    await new Promise((resolve) => setTimeout(resolve, 120));
    assert.equal(engine.getState().track!.title, "Song 2");
    assert.equal(elements[1].paused, false);
    assert.equal(elements[0].paused, false, "the last song's tail is not cut off");
    elements[0].dispatchEvent(new Event("ended"));
    await new Promise((resolve) => setTimeout(resolve, 260));
    assert.equal(engine.getState().track!.title, "Song 2");
    assert.equal(elements[0].getAttribute("src"), null);
  } finally { engine.dispose(); }
});

test("a sleep timer fades and pauses, then the volume is back; End of this song leaves the next one waiting", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const { engine, elements } = setup();
  const sounding = () => elements.filter((element) => !element.paused);
  try {
    await engine.execute({ action: "items", items: tracks(3) });
    await engine.execute({ action: "volume", value: 80 });
    await engine.execute({ action: "sleep", value: 15 });
    assert.equal(engine.getDeviceState().sleepAt, Date.now() + 900_000);
    t.mock.timers.tick(890_000);
    assert.equal(sounding()[0]!.volume, .8);
    for (let i = 0; i < 50; i++) t.mock.timers.tick(100);
    assert.ok(Math.abs(sounding()[0]!.volume - .4) < .02);
    assert.equal(engine.getState().volume, 80, "the listener's own volume doesn't move");
    for (let i = 0; i < 50; i++) t.mock.timers.tick(100);
    assert.equal(sounding().length, 0);
    assert.deepEqual([engine.getState().sleepAt, engine.getState().slept, elements[0].volume], [null, true, .8]);

    await engine.execute({ action: "resume" });
    assert.equal(engine.getState().slept, false);
    await engine.execute({ action: "sleep", value: -1 });
    elements[0].currentTime = 89.9;
    elements[0].dispatchEvent(new Event("timeupdate"));
    elements[0].dispatchEvent(new Event("ended"));
    for (let i = 0; i < 10; i++) await new Promise((resolve) => setImmediate(resolve));
    assert.equal(engine.getState().track!.title, "Song 2");
    assert.deepEqual([sounding().length, engine.getState().playing, engine.getState().time, engine.getState().slept], [0, false, 0, true]);
  } finally { engine.dispose(); }
});

test("original DSP preserves headroom, applies EQ, schedules equal-power fades and resets to bypass", async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { configurable: true, value: { AudioContext: ContextFixture } });
  const a = audioFixture(), b = audioFixture();
  const dsp = new BrowserDSP([a, b]);
  try {
    await dsp.configure({ ...defaultDsp, enabled: true, bands: [6, 0, 0, 0, 0, 0, 0, 0, 0, 0], crossfade: 4 });
    const context = contexts.at(-1)!;
    assert.equal(context.nodes[1]!.gain.value, 6);
    assert.ok(Math.abs(context.nodes[11]!.gain.value - 10 ** (-15.1 / 20)) < 1e-8);
    dsp.fade(a, b, 4);
    const out = context.nodes[13]!.gain.curves[0]!, incoming = context.nodes[15]!.gain.curves[0]!;
    for (let i = 0; i < 64; i++) assert.ok(Math.abs(out[i]! ** 2 + incoming[i]! ** 2 - 1) < 1e-6);
    dsp.select(a);
    assert.equal(context.nodes[13]!.gain.value, 1); assert.equal(context.nodes[15]!.gain.value, 0);
    dsp.normalize(a, -4);
    await dsp.configure({ ...dsp.settings, normalize: true });
    assert.ok(Math.abs(context.nodes[14]!.gain.value - 10 ** (-4 / 20)) < 1e-8);
    await dsp.configure(defaultDsp);
    assert.equal(context.nodes[1]!.gain.value, 0); assert.equal(context.nodes[11]!.gain.value, 1);
    assert.equal(context.nodes[12]!.ratio.value, 1);
    await assert.rejects(dsp.configure({ ...defaultDsp, preamp: 1 }));
    assert.deepEqual(dsp.settings, defaultDsp);
    await dsp.configure({ ...defaultDsp, loudnessContour: true, limiter: true });
    assert.equal(context.nodes[17]!.gain.value, 4.5);
    assert.equal(context.nodes[18]!.gain.value, 3.0);
    assert.equal(context.nodes[19]!.ratio.value, 20);
  } finally {
    dsp.dispose();
    if (previous) Object.defineProperty(globalThis, "window", previous);
    else Reflect.deleteProperty(globalThis, "window");
  }
});

test("Smart Fades v2 aligns beatgrids, scores Camelot keys, protects vocals, and supports v1 fallback", () => {
  const [from, to] = tracks(2);
  const v2Base = {
    version: 2 as const,
    algorithm: "mint-dsp-v2" as const,
    fingerprint: { sha256: "a".repeat(64), bytes: 1024, mtimeMs: 1000 },
    measuredAt: new Date().toISOString(),
    durationSec: 180,
    leadingSilenceSec: 0.4,
    trailingSilenceSec: 0.8,
    integratedLufs: -14,
    truePeakDbtp: -1,
    lraLu: 6,
    shortTermMaxLufs: -11,
    crestFactorDb: 9,
    energy: {
      rms: 0.25,
      peak: 0.8,
      dynamicRangeDb: 8,
      spectralCentroidHz: 1800,
      spectralRolloffHz: 4200,
      spectralFlatness: 0.12,
      zeroCrossingRate: 0.08,
      spectralFlux: 0.18,
    },
    tempo: { bpm: 120, confidence: 0.85, tempoStability: 0.9, firstDownbeatSec: 0.5, beatIntervalSec: 0.5, timeSignature: "4/4" as const },
    key: { name: "A minor", camelot: "8A", openKey: "1m", scale: "minor" as const, confidence: 0.82 },
    structure: {
      introEndSec: 8,
      outroStartSec: 168,
      firstPeakSec: 16,
      fadeInContourDb: [-36, -24, -16, -12, -8, -6, -4, -3, -2, -2, -1, -1, -1, 0, 0, 0],
      fadeOutContourDb: [0, 0, -1, -2, -3, -5, -8, -11, -14, -16, -20, -25, -30, -36, -44, -55],
    },
    classification: {
      genres: [{ name: "Electronic", subgenre: "House", confidence: 0.84 }],
      moods: [{ name: "energetic" as const, confidence: 0.8 }, { name: "party" as const, confidence: 0.65 }],
      valence: 0.68,
      arousal: 0.78,
      danceability: 0.85,
      voiceInstrumental: { label: "instrumental" as const, vocalPresence: 0.18, confidence: 0.82 },
    },
    waveform: new Array(256).fill(0.3),
    similarity: { method: "audio-embedding-v2" as const, confidence: 0.9, vector: new Array(64).fill(0.1) },
    provenance: { engine: "ffmpeg+mint-dsp-v2", sampleRate: 16000, notes: ["Synthetic v2 fixture"] },
  };
  const outgoing = analysisSchema.parse(v2Base);
  const incoming = analysisSchema.parse({
    ...v2Base,
    key: { ...v2Base.key, name: "C major", camelot: "8B", openKey: "1d", scale: "major" as const },
  });
  assert.equal(camelotCompatibility(outgoing.key, incoming.key).match, "relative");
  const harmonicPlan = smartTransition({
    from: { ...from!, albumId: "al_one" },
    to: { ...to!, albumId: "al_two" },
    outgoing,
    incoming,
    settings: { ...defaultDsp, fadeMode: "smart", crossfade: 8, albumSafe: true },
    shuffled: true,
    outgoingDuration: 180,
  });
  assert.ok(harmonicPlan.seconds > 0);
  assert.match(harmonicPlan.reason, /120 BPM/);
  assert.match(harmonicPlan.reason, /8A → 8B relative key/);
  const browserResult = playerAnalysisSchema.parse({
    version: v2Base.version, algorithm: v2Base.algorithm, measuredAt: v2Base.measuredAt,
    durationSec: v2Base.durationSec, integratedLufs: v2Base.integratedLufs,
    truePeakDbtp: v2Base.truePeakDbtp, lraLu: v2Base.lraLu, crestFactorDb: v2Base.crestFactorDb, leadingSilenceSec: v2Base.leadingSilenceSec,
    trailingSilenceSec: v2Base.trailingSilenceSec, waveform: v2Base.waveform, tempo: v2Base.tempo,
    key: v2Base.key, structure: v2Base.structure,
    classification: v2Base.classification,
  });
  assert.equal(normalizationGain(browserResult, -16), normalizationGain(outgoing, -16));
  assert.deepEqual(smartTransition({
    from: { ...from!, albumId: "al_one" }, to: { ...to!, albumId: "al_two" },
    outgoing: browserResult, incoming,
    settings: { ...defaultDsp, fadeMode: "smart", crossfade: 8, albumSafe: true },
    shuffled: true, outgoingDuration: 180,
  }), harmonicPlan);
  const browserV1 = playerAnalysisSchema.parse({
    version: 1, algorithm: "mint-dsp-v1", measuredAt: v2Base.measuredAt,
    durationSec: 180, integratedLufs: -14, truePeakDbtp: -1,
    leadingSilenceSec: 0.4, trailingSilenceSec: 0.8, waveform: v2Base.waveform,
    tempo: { bpm: 120, confidence: 0.85 }, key: { name: "A minor", confidence: 0.82 },
  });
  assert.match(smartTransition({
    from: from!, to: to!, outgoing: browserV1, incoming: browserResult,
    settings: { ...defaultDsp, fadeMode: "smart", crossfade: 8, albumSafe: false },
    shuffled: true, outgoingDuration: 180,
  }).reason, /Smart Fade/);

  const vocalOut = analysisSchema.parse({
    ...v2Base,
    waveform: new Array(256).fill(0.6),
    classification: { ...v2Base.classification, voiceInstrumental: { label: "vocal" as const, vocalPresence: 0.85, confidence: 0.9 } },
  });
  const vocalIn = analysisSchema.parse({
    ...v2Base,
    waveform: new Array(256).fill(0.6),
    classification: { ...v2Base.classification, voiceInstrumental: { label: "vocal" as const, vocalPresence: 0.82, confidence: 0.88 } },
  });
  const vocalPlan = smartTransition({
    from: { ...from!, albumId: "al_one" },
    to: { ...to!, albumId: "al_two" },
    outgoing: vocalOut,
    incoming: vocalIn,
    settings: { ...defaultDsp, fadeMode: "smart", crossfade: 8 },
    shuffled: true,
    outgoingDuration: 180,
  });
  assert.match(vocalPlan.reason, /vocal boundary protected/);
  assert.ok(vocalPlan.seconds <= 8 * 0.5);

  const quietInterlude = analysisSchema.parse({ ...v2Base, integratedLufs: -24, truePeakDbtp: -8, lraLu: 16 });
  assert.equal(normalizationGain(quietInterlude, -16, { mode: "auto", sameAlbumSequence: true }), 3);
  assert.ok(normalizationGain(quietInterlude, -16, { mode: "track", sameAlbumSequence: false }) > 3);
});

test("failed standby preload is not retried on every timeupdate, and pause cancels a real transition", async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { configurable: true, value: { AudioContext: ContextFixture } });
  const fixture = setup();
  try {
    await fixture.engine.execute({ action: "dsp", settings: { ...defaultDsp, crossfade: 4, albumSafe: false } });
    await fixture.engine.execute(library);
    let loads = 0;
    fixture.elements[1].load = () => { loads++; };
    fixture.elements[0].currentTime = 82;
    fixture.elements[0].dispatchEvent(new Event("timeupdate"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(loads, 1);
    fixture.elements[1].dispatchEvent(new Event("error"));
    fixture.elements[0].dispatchEvent(new Event("timeupdate"));
    fixture.elements[0].dispatchEvent(new Event("timeupdate"));
    assert.equal(loads, 1); assert.equal(fixture.quiet.length, 1); assert.deepEqual(fixture.errors, []);
    await fixture.engine.execute({ action: "seek", value: 87_000 });
    fixture.elements[0].dispatchEvent(new Event("timeupdate"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(fixture.engine.getState().transitioning, true);
    assert.equal(fixture.engine.getState().track!.title, "Song 2");
    // Autoplay or the listener adding a song doesn't cut the fade off.
    await fixture.engine.execute({ action: "add-to-queue", item: tracks(1)[0]! });
    assert.equal(fixture.engine.getState().transitioning, true);
    assert.equal(fixture.elements[0].paused, false);
    fixture.engine.pause();
    assert.equal(fixture.engine.getState().transitioning, false);
    assert.ok(fixture.elements.every((element) => element.paused));
    assert.equal(fixture.elements[0].getAttribute("src"), null);
  } finally {
    fixture.engine.dispose();
    if (previous) Object.defineProperty(globalThis, "window", previous);
    else Reflect.deleteProperty(globalThis, "window");
  }
});

const flush = () => new Promise((resolve) => setImmediate(resolve));

test("a broken song is tried again from its position, then skipped; three in a row stop where it began", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { engine, elements, errors } = setup(tracks(6)), [audio] = elements;
  const fail = async () => { audio.dispatchEvent(new Event("error")); await flush(); };
  const retry = async () => { t.mock.timers.tick(2000); await flush(); };
  try {
    await engine.execute(library);
    audio.currentTime = 40; audio.dispatchEvent(new Event("timeupdate"));
    await fail();
    assert.equal(audio.getAttribute("src"), null);
    assert.equal(engine.getState().playing, true); assert.equal(engine.getState().time, 40_000);
    await engine.execute({ action: "seek", value: 30_000 });
    await retry();
    assert.equal(engine.getState().track!.title, "Song 1"); assert.equal(audio.currentTime, 30);
    assert.deepEqual(errors, []);
    await fail();
    assert.equal(engine.getState().track!.title, "Song 2"); assert.equal(engine.getState().playing, true);
    assert.deepEqual(errors, ["Couldn’t play Song 1. Skipped."]);
    for (let i = 0; i < 2; i++) { await fail(); await retry(); await fail(); }
    assert.equal(engine.getState().playing, false); assert.equal(engine.getState().track!.title, "Song 1");
    assert.equal(engine.getState().time, 30_000); assert.match(errors.at(-1)!, /Playback stopped/);
    await engine.execute({ action: "toggle" });
    assert.ok(audio.src); assert.equal(audio.currentTime, 30); assert.equal(engine.getState().playing, true);
    audio.currentTime = 34; audio.dispatchEvent(new Event("timeupdate"));
    await fail(); await retry();
    assert.equal(engine.getState().track!.title, "Song 1", "playing for a while earns another try");
    assert.equal(engine.getState().playing, true);
  } finally { engine.dispose(); }
});

test("in a Jam a broken song waits for the Jam to move on, and the listener's repeat rests", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { engine, elements, errors } = setup(tracks(3)), [audio] = elements;
  try {
    await engine.execute({ action: "repeat" }); await engine.execute({ action: "repeat" });
    assert.equal(engine.getState().repeat, 2);
    await engine.execute({ action: "items", items: tracks(2), index: 1, position: 5000, shared: true });
    audio.dispatchEvent(new Event("ended")); await flush();
    assert.equal(engine.getState().track!.title, "Song 2"); assert.equal(engine.getState().playing, false);
    await engine.execute({ action: "items", items: tracks(2), index: 0, position: 5000, shared: true });
    audio.dispatchEvent(new Event("error")); await flush();
    t.mock.timers.tick(2000); await flush();
    audio.dispatchEvent(new Event("error")); await flush();
    const state = engine.getState();
    assert.deepEqual([state.track!.title, state.playing, state.failed], ["Song 1", false, true]);
    assert.deepEqual(errors, ["Couldn’t play Song 1."]);
    await engine.execute({ action: "resume" });
    assert.deepEqual([engine.getState().playing, engine.getState().failed], [true, false]);
  } finally { engine.dispose(); }
});

test("pausing while a broken song waits ends the wait, and a one-song repeat stops instead of looping", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { engine, elements, errors } = setup(tracks(1)), [audio] = elements;
  try {
    await engine.execute(library);
    await engine.execute({ action: "repeat" }); await engine.execute({ action: "repeat" });
    audio.dispatchEvent(new Event("error")); await flush();
    await engine.execute({ action: "toggle" });
    t.mock.timers.tick(5000); await flush();
    assert.equal(engine.getState().playing, false); assert.equal(audio.getAttribute("src"), null);
    await engine.execute({ action: "toggle" });
    assert.equal(engine.getState().playing, true);
    audio.dispatchEvent(new Event("error")); await flush(); t.mock.timers.tick(2000); await flush();
    audio.dispatchEvent(new Event("error")); await flush();
    assert.equal(engine.getState().playing, false); assert.deepEqual(errors, ["Couldn’t play Song 1."]);
  } finally { engine.dispose(); }
});

test("offline, Next finds the next downloaded song but a picked song that isn't downloaded only says why", async () => {
  const rows = tracks(4), saved = [rows[0]!.id, rows[3]!.id];
  const { engine, elements } = setup(rows, new MemoryStorage(), "member-one", undefined, async (track) => {
    if (!saved.includes(track.id)) throw new Error("Reconnect to play this song.");
    return `/saved/${track.id}`;
  });
  try {
    await engine.execute({ action: "items", items: rows });
    await engine.execute({ action: "next" });
    assert.equal(engine.getState().track!.title, "Song 4"); assert.equal(engine.getState().playing, true);
    await assert.rejects(engine.execute({ action: "skip", queueId: engine.getState().queue[1]!.queueId! }), /Reconnect/);
    assert.equal(engine.getState().track!.title, "Song 2"); assert.equal(engine.getState().playing, false);
    assert.equal(elements[0].getAttribute("src"), null, "Play must not bring back the last song");
  } finally { engine.dispose(); }
});

test("a blocked autoplay never skips a song", async () => {
  const { engine, elements, errors } = setup();
  try {
    elements[0].play = async () => { throw new DOMException("blocked", "NotAllowedError"); };
    await engine.execute(library); await flush();
    assert.equal(engine.getState().track!.title, "Song 1"); assert.equal(engine.getState().playing, false);
    assert.deepEqual(errors, []);
  } finally { engine.dispose(); }
});

test("failed extras stay quiet, and an unanswered next page is not asked for on every timeupdate", async () => {
  const rows = tracks(220).map((track) => ({ ...track, queueId: randomUUID() })), id = randomUUID();
  let reads = 0;
  const fetcher: typeof fetch = async (_input, init) => {
    if (init?.method === "GET") { reads++; return Response.json({ error: "Busy" }, { status: 503 }); }
    return Response.json({ context: { id, revision: 1, total: 220, offset: 0, position: 0, shuffle: false }, items: rows.slice(0, 1) });
  };
  const { engine, elements, errors, quiet } = setup(rows, new MemoryStorage(), "member-one", fetcher, undefined, async () => { throw new Error("No analysis"); });
  try {
    await engine.execute(library); await flush();
    elements[0].currentTime = 80;
    for (let i = 0; i < 3; i++) { elements[0].dispatchEvent(new Event("timeupdate")); await new Promise((resolve) => setTimeout(resolve, 5)); }
    assert.equal(reads, 1); assert.deepEqual(quiet, ["No analysis", "Busy"]); assert.deepEqual(errors, []);
    await assert.rejects(engine.execute({ action: "next" }), /Busy/);
    assert.equal(reads, 2, "Next asks again at once");
  } finally { engine.dispose(); }
});

test("listeners read plain words while the cause goes to the quiet report", () => {
  assert.match(playbackMessage(new DOMException("demuxer", "NotSupportedError")), /couldn’t play/);
  assert.match(playbackMessage(new TypeError("Failed to fetch")), /connection/);
  assert.equal(playbackMessage(new Error("Reconnect to play this song.")), "Reconnect to play this song.");
});

test("spread shuffle keeps every item and separates a dominant artist", async () => {
  const { spreadShuffled } = await import("@mint/client/queue");
  const items = [...Array.from({ length: 10 }, (_, i) => ({ id: `a${i}`, artist: "A" })), ...Array.from({ length: 10 }, (_, i) => ({ id: `b${i}`, artist: "B" }))];
  for (let run = 0; run < 20; run++) {
    const result = spreadShuffled(items, (item) => item.artist);
    assert.deepEqual(result.map((item) => item.id).sort(), items.map((item) => item.id).sort());
    let streak = 1, longest = 1;
    for (let i = 1; i < result.length; i++) { streak = result[i]!.artist === result[i - 1]!.artist ? streak + 1 : 1; longest = Math.max(longest, streak); }
    assert.ok(longest <= 2, `longest same-artist run was ${longest}`);
  }
});

test("Sing holds the song until its copy is there, unless the listener presses Play", { timeout: 15_000 }, async () => {
  const first = tracks(1)[0]!.id;
  let state: SingCopy = "working";
  const { engine, elements } = setup(undefined, undefined, undefined, undefined, undefined, undefined, async (id) => ({ state: id === first ? state : "working" }));
  const until = async (singCopy: PlayerState["singCopy"]) => { while (engine.getState().singCopy !== singCopy) await new Promise((resolve) => setTimeout(resolve, 20)); };
  try {
    await engine.execute(library);
    elements[0].currentTime = 10;
    await engine.execute({ action: "sing", value: 20 });
    await until("waiting");
    assert.equal(engine.getState().playing, false);
    state = "ready";
    await until("ready");
    await flush();
    assert.deepEqual([engine.getState().playing, engine.getState().time], [true, 10_000]);
    assert.match(elements[0].src, /^\/api\/player\/sing\//);
    await engine.execute({ action: "next" });
    await until("waiting");
    await engine.execute({ action: "toggle" });
    await until("working");
    assert.equal(engine.getState().playing, true);
    await new Promise((resolve) => setTimeout(resolve, 2500));
    assert.equal(engine.getState().playing, true, "It isn't held again");
    await engine.execute({ action: "next" });
    await until("waiting");
    await engine.execute({ action: "sing", value: null });
    assert.deepEqual([engine.getState().playing, engine.getState().singCopy], [true, undefined]);
  } finally { engine.dispose(); }
});

test("Sing lowers the voice live, survives a song change, and is never saved", async () => {
  const fixture = setup();
  await fixture.engine.execute(library);
  await fixture.engine.execute({ action: "sing", value: 20 });
  await fixture.engine.execute({ action: "sing", value: 140 });
  assert.equal(fixture.engine.getState().sing, 100);
  await fixture.engine.execute({ action: "next" });
  assert.equal(fixture.engine.getState().sing, 100);
  fixture.engine.dispose();
  const restored = setup(undefined, fixture.storage);
  assert.equal(restored.engine.getState().sing, undefined);
  restored.engine.dispose();
});

test("loading covers the queue request and a stalled song, and always ends", { timeout: 5000 }, async () => {
  const { engine, elements } = setup();
  const stall = (readyState: number, name: string) => {
    (elements[0] as { readyState: number }).readyState = readyState; elements[0].dispatchEvent(new Event(name));
  };
  try {
    const opening = engine.execute(library);
    assert.equal(engine.getState().loading, true);
    await opening;
    assert.equal(engine.getState().loading, false);
    stall(2, "waiting");
    assert.deepEqual([engine.getState().playing, engine.getState().loading], [true, true]);
    stall(4, "playing");
    assert.equal(engine.getState().loading, false);
    stall(2, "waiting");
    await engine.execute({ action: "toggle" });
    assert.equal(engine.getState().loading, false, "a paused song is not loading");
    stall(4, "canplay");
    // The file never becomes playable: the failure, not the pending play(), ends the wait.
    elements[0].play = () => new Promise<void>(() => {});
    void engine.execute({ action: "toggle" });
    assert.equal(engine.getState().loading, true);
    elements[0].dispatchEvent(new Event("error"));
    assert.equal(engine.getState().loading, false);
  } finally { engine.dispose(); }
});

test("pausing a song that has not started yet stops the loading state at once", { timeout: 5000 }, async () => {
  const fetcher: typeof fetch = (_input, init) => new Promise((_resolve, reject) =>
    init!.signal!.addEventListener("abort", () => reject(new DOMException("Stopped", "AbortError")), { once: true }));
  const { engine, errors } = setup(tracks(2), new MemoryStorage(), "member-one", fetcher);
  const opening = engine.execute(library);
  assert.equal(engine.getState().loading, true);
  engine.pause();
  assert.equal(engine.getState().loading, false);
  await assert.rejects(opening, { name: "AbortError" });
  assert.deepEqual(errors, []);
  engine.dispose();
});

test("the browser tab names the song only while it plays or starts", () => {
  const state: PlayerState = { playing: true, track: tracks(1)[0]!, time: 0, duration: 0, volume: 100, shuffle: false, repeat: 0, queue: [], queueOffset: 0, queueTotal: 1 };
  assert.equal(tabTitle(state), "Song 1 · Mint Test");
  assert.equal(tabTitle({ ...state, track: { ...state.track!, artist: undefined } }), "Song 1");
  assert.equal(tabTitle({ ...state, playing: false, loading: true }), "Song 1 · Mint Test");
  assert.equal(tabTitle({ ...state, playing: false }), null);
  assert.equal(tabTitle({ ...state, track: null }), null);
});

test("playing along keeps the song going while the next one changes, and lets go of speed and crossfade", async () => {
  const { engine, elements } = setup(tracks(1));
  const [one, two, three] = tracks(3);
  await engine.follow([one!, two!], { position: 12_000, playing: true });
  assert.equal(engine.alongState().position, 12);
  assert.deepEqual([engine.alongState().trackId, engine.alongState().nextId, engine.alongState().playing], [one!.id, two!.id, true]);
  engine.setSpeed(1.02);
  const src = elements[0]!.src;
  await engine.follow([three!]);
  assert.equal(elements[0]!.src, src);
  assert.equal(engine.alongState().position, 12);
  assert.equal(engine.alongState().nextId, three!.id);
  await engine.follow(null);
  assert.equal(elements[0]!.playbackRate, 1);
  assert.equal(engine.isFollowing, false);
  engine.dispose();
});

test("a device playing along is never the one shown", () => {
  const device = (id: string, along?: boolean) => ({ id, online: true, lastSeenAt: id, state: { playing: true, trackId: "t", along } });
  assert.equal(chooseAccountPlayback([device("9", true), device("1")], null, false)?.id, "1");
  assert.equal(chooseAccountPlayback([device("9", true)], null, false, "9"), null);
});

test("music moves to a speaker and back, with the speaker's own loudness", async () => {
  const { engine, elements, storage } = setup(tracks(1));
  const [one, two] = tracks(2), speaker = audioFixture();
  await engine.execute({ action: "items", items: [one!, two!], position: 10_000 });
  await engine.execute({ action: "volume", value: 90 });
  speaker.volume = 0.3;
  await engine.playOn(speaker);
  assert.deepEqual([elements[0]!.getAttribute("src"), speaker.currentTime, speaker.paused, engine.getState().volume], [null, 10, false, 30]);
  assert.match([...Array(storage.length)].map((_, i) => storage.getItem(storage.key(i)!)).join(), /"volume":90/);
  speaker.dispatchEvent(new Event("ended"));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(engine.getState().track?.id, two!.id);
  assert.equal((speaker as unknown as { track: PlayerItem }).track.id, two!.id);
  speaker.currentTime = 7;
  await engine.playOn(null);
  assert.deepEqual([elements[0]!.currentTime, elements[0]!.paused, speaker.getAttribute("src"), engine.getState().volume], [7, false, null, 90]);
  engine.dispose();
});

test("a speaker gets a fresh link, then MP3, and says when it can't reach the server", async () => {
  const media = { playerState: "PLAYING", idleReason: null as string | null, getEstimatedTime: () => 4, addUpdateListener(fn: (alive: boolean) => void) { changed = () => fn(true); }, play() {}, pause() {}, seek() {} };
  let changed = () => {}, refuse = false, lost = 0;
  const loads: { media: { url: string }; currentTime: number }[] = [], asked: boolean[] = [];
  const cast = { media: { MediaInfo: class { constructor(public url: string) {} }, MusicTrackMediaMetadata: class {}, LoadRequest: class { constructor(public media: object) {} }, SeekRequest: class {} } };
  Object.defineProperty(globalThis, "window", { value: { chrome: { cast } }, configurable: true });
  Object.defineProperty(globalThis, "location", { value: new URL("https://mint.example/app"), configurable: true });
  try {
    const session = { getCastDevice: () => ({ friendlyName: "Kitchen" }), getVolume: () => 0.4, setVolume: async () => null, getMediaSession: () => media,
      loadMedia: async (request: unknown) => { loads.push(request as typeof loads[number]); return refuse ? "load_failed" : null; } };
    const element = new CastElement(session, () => { lost++; }, async (id, mp3) => { asked.push(mp3); return { url: id, type: "audio/flac" }; });
    const heard: string[] = [];
    for (const name of ["ended", "error", "pause"]) element.addEventListener(name, () => heard.push(name));
    element.track = tracks(1)[0]!; element.src = "/song"; element.currentTime = 12;
    await element.play();
    assert.deepEqual([loads[0]!.currentTime, element.currentTime, element.paused, asked[0]], [12, 4, false, false]);
    media.playerState = "PAUSED"; changed();
    media.playerState = "IDLE"; media.idleReason = "FINISHED"; changed();
    assert.deepEqual(heard, ["pause", "ended"]);

    const far = new CastElement(session, () => { lost++; }, async (id, mp3) => { asked.push(mp3); return { url: id, type: "audio/flac" }; });
    refuse = true; asked.length = 0;
    for (let i = 0; i < 2; i++) { far.track = tracks(1)[0]!; far.src = "/song"; await far.play(); }
    assert.deepEqual([asked, lost], [[false, true], 1]);
    element.src = ""; far.src = "";
  } finally { Reflect.deleteProperty(globalThis, "window"); Reflect.deleteProperty(globalThis, "location"); }
});
