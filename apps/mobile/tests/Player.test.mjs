import { test } from "node:test";
import assert from "node:assert/strict";
import { createTransport } from "../src/features/player/engine.ts";

const first = { id: "a", title: "First", artist: "Test", duration: 90000 };
const second = { ...first, id: "b", title: "Second" };
const tick = () => new Promise(resolve => setImmediate(resolve));

function setup(audio = async track => ({ uri: track.id })) {
  const storage = new Map(), players = [], history = [], notices = [];
  const client = {
    server: "https://example.invalid", user: { id: "listener" },
    read: key => storage.get(key), write: (key, data) => storage.set(key, structuredClone(data)),
    audio, request: async (path, method, body) => history.push({ path, method, body }),
  };
  const create = source => {
    const player = {
      source, isLoaded: true, playing: false,
      addListener(name, callback) {
        if (name === "mintRemote") {
          this.remote = command => callback({ command });
          return { remove() {} };
        }
        this.update = (position, ended = false) => callback({
          isLoaded: true, currentTime: position, playing: this.playing, duration: 90, didJustFinish: ended,
        });
        this.report = status => callback({ isLoaded: false, isBuffering: false, playing: false, currentTime: 0, duration: 0, ...status });
        return { remove() {} };
      },
      async seekTo(seconds) { this.seek = seconds; },
      play() { this.playing = true; }, pause() { this.playing = false; },
      setActiveForLockScreen(active, metadata) { this.metadata = metadata; },
      replace(source) { this.source = source; this.replaced = (this.replaced ?? 0) + 1; },
      setPlaybackRate() {}, clearLockScreenControls() { this.cleared = true; }, release() { this.released = true; },
    };
    players.push(player);
    return player;
  };
  const start = (speech, lockScreenAvailable, like, output) => createTransport(client, text => notices.push(text), create, () => "event", speech, lockScreenAvailable, like, undefined, output);
  return { start, players, notices, history, client };
}

test("Expo Go plays foreground audio without starting the native lock-screen service", async () => {
  const { start, players } = setup();
  const engine = start(undefined, false);
  engine.controls.play([first]);
  await tick();
  assert.equal(players[0].playing, true);
  assert.equal(players[0].metadata, undefined);
  engine.dispose();
});

test("DJ speech can be turned off, ducks music, and restores gain on error or pause", async () => {
  const { start, players } = setup();
  const lines = [];
  let stopped = false;
  const engine = start({
    speak(text, options) { lines.push(options); options.onStart(); },
    async stop() { stopped = true; },
  });
  const p = engine.controls;
  const voice = { language: "en", rate: 1, pitch: 1 };
  p.play([first]);
  p.configure({ spoken: false });
  p.announce("Turned off", voice);
  await tick();
  assert.equal(lines.length, 0);
  p.configure({ spoken: true, volume: 50 });
  p.announce("Intro", voice);
  assert.ok(players[0].volume < .5);
  lines[0].onError();
  assert.equal(players[0].volume, .5);
  p.announce("Read again", voice);
  p.toggle();
  assert.ok(stopped);
  assert.equal(players[0].volume, .5);
  engine.dispose();
});

test("server introductions release the clip and file on finish, skip and transport disposal", async () => {
  const { start, players, client } = setup();
  let disposed = 0;
  client.speech = async path => ({ uri: `file://${path}`, dispose() { disposed++; } });
  const engine = start(), p = engine.controls;
  p.configure({ spoken: true });
  p.play([first, second]);
  const voice = { language: "en", rate: 1, pitch: 1, sound: "/say/intro" };
  p.announce("intro", voice);
  await tick();
  const clip = players[1];
  assert.equal(clip.source.uri, "file:///say/intro");
  assert.equal(players[0].volume, 1);
  clip.update(1);
  assert.ok(players[0].volume < 1);
  clip.update(2, true);
  assert.ok(clip.released);
  assert.equal(players[0].volume, 1);
  p.announce("again", voice);
  await tick();
  p.next();
  assert.ok(players[2].released);
  p.announce("last", voice);
  await tick();
  engine.dispose();
  assert.ok(players[3].released);
  assert.equal(disposed, 3);
});

test("the server speaks unless the persona has no voice there, falls back locally and discards late clips", async () => {
  const { start, players, client } = setup();
  const local = [], pending = Promise.withResolvers();
  let calls = 0, disposed = false;
  client.speech = async () => {
    if (++calls === 1) throw new Error("unavailable");
    return pending.promise;
  };
  const engine = start({ speak(text, options) { local.push(text); options.onDone(); }, async stop() {} });
  const p = engine.controls;
  const voice = { language: "en", rate: 1, pitch: 1, sound: "/say/intro" };
  p.configure({ spoken: true });
  p.play([first]);
  p.announce("local", { ...voice, sound: undefined });
  await tick();
  assert.equal(calls, 0);
  p.announce("fallback", voice);
  await tick();
  p.announce("cancelled", voice);
  engine.dispose();
  pending.resolve({ uri: "file://late", dispose() { disposed = true; } });
  await tick();
  assert.deepEqual(local, ["local", "fallback"]);
  assert.equal(players.length, 1);
  assert.equal(disposed, true);
});

test("Android processing restores per listener and follows both decks without affecting speech", async () => {
  const { start, players, client } = setup();
  const calls = new Map();
  const engine = start();
  const tone = { ...engine.snapshot().tone, mono: true, compressor: true, enabled: true, preamp: -10 };
  engine.controls.configure({ tone, fadeMode: "fixed", spoken: true });
  engine.dispose();
  const next = createTransport(client, assert.fail, source => {
    const player = {
      isLoaded: true, setMintDsp(json) { calls.set(source.uri, JSON.parse(json)); },
      play() {}, pause() {}, release() {}, setPlaybackRate() {}, clearLockScreenControls() {},
      setActiveForLockScreen() {}, addListener(_, callback) { this.progress = callback; return { remove() {} }; },
    };
    players.push(player);
    return player;
  }, () => "event");
  assert.deepEqual(next.snapshot().tone, tone);
  client.speech = async () => ({ uri: "speech", dispose() {} });
  next.controls.play([first, second]);
  next.controls.announce("Intro", { sound: "/say/intro", language: "en", rate: 1, pitch: 1 });
  await tick();
  assert.equal(players.length, 2);
  assert.deepEqual(calls.get("a"), { ...tone, fading: true });
  players[0].progress({ isLoaded: true, playing: true, currentTime: 75, duration: 90 });
  await tick();
  assert.deepEqual(calls.get("b"), calls.get("a"));
  next.controls.configure({ tone: { ...tone, mono: false } });
  assert.equal(calls.get("a").mono, false);
  assert.equal(calls.get("b").mono, false);
  assert.ok(!calls.has("speech"));
  next.dispose();
});

test("Sing turns the singer down on every player and is forgotten on restart", async () => {
  const { start, players, client } = setup();
  const levels = [];
  const engine = createTransport(client, assert.fail, () => {
    const at = players.length;
    const player = {
      isLoaded: true, setMintDsp() {}, setMintVoice(level) { levels.push([at, level]); },
      play() {}, pause() {}, release() {}, setPlaybackRate() {}, clearLockScreenControls() {},
      setActiveForLockScreen() {}, addListener() { return { remove() {} }; },
    };
    players.push(player);
    return player;
  }, () => "event");
  engine.controls.singAt(20);
  engine.controls.play([first, second]);
  await tick();
  assert.deepEqual(levels, [[0, .2]]);
  engine.controls.singAt(55);
  assert.deepEqual(levels.at(-1), [0, .55]);
  engine.controls.singAt(undefined);
  assert.deepEqual(levels.at(-1), [0, 1]);
  engine.controls.singAt(30);
  engine.dispose();
  const next = start();
  assert.equal(next.snapshot().sing, undefined);
  next.dispose();
});

test("Sing moves to the copy with the singer apart in the middle of the song, as one listen", async () => {
  const { start, players, client, history } = setup();
  let state = "working";
  const forgotten = [];
  client.sing = { want: async () => state, source: id => ({ uri: `copy-${id}` }), forget: id => forgotten.push(id) };
  const engine = start();
  engine.controls.play([first, second]);
  await tick();
  players[0].currentTime = 10;
  players[0].update(10);
  engine.controls.singAt(20);
  await tick();
  assert.equal(engine.snapshot().singCopy, "working");
  assert.equal(players.length, 1);
  state = "ready";
  engine.controls.singAt(undefined);
  engine.controls.singAt(20);
  await tick();
  assert.equal(players[1].source.uri, "copy-a");
  assert.equal(players[1].seek, 12);
  // The song reaches the spot where the copy waits.
  players[0].currentTime = 12;
  await new Promise(resolve => setTimeout(resolve, 2100));
  assert.equal(players[1].playing, true);
  assert.equal(engine.snapshot().singCopy, "ready");
  assert.equal(engine.snapshot().index, 0);
  assert.equal(history.length, 0);
  // Broken: the ordinary song carries on from there.
  players[1].report({ playbackState: "failed" });
  await tick();
  assert.deepEqual(forgotten, ["a"]);
  assert.equal(engine.snapshot().singCopy, undefined);
  engine.dispose();
});

test("Sing holds the song until its copy is there, as one listen, unless the listener presses Play", async () => {
  const { start, players, client, history } = setup();
  let state = "working";
  client.sing = { want: async () => state, source: id => ({ uri: `copy-${id}` }), forget() {} };
  const engine = start(), wait = () => new Promise(resolve => setTimeout(resolve, 1100));
  engine.controls.play([first, second]);
  await tick();
  players[0].update(10);
  engine.controls.screenOn(true);
  engine.controls.singAt(20);
  await tick();
  assert.equal(players[0].playing, false);
  assert.equal(engine.snapshot().singCopy, "waiting");
  state = "ready";
  await wait();
  assert.equal(players[0].source.uri, "copy-a");
  assert.equal(players[0].seek, 10);
  assert.equal(players[0].playing, true);
  assert.equal(engine.snapshot().singCopy, "ready");
  assert.equal(history.length, 0);
  // The next song isn't ready either, and this time nobody wants to wait.
  state = "working";
  engine.controls.next();
  await tick(); await tick();
  assert.equal(engine.snapshot().singCopy, "waiting");
  engine.controls.toggle();
  assert.equal(players[0].playing, true);
  await wait();
  assert.equal(engine.snapshot().singCopy, "working");
  assert.equal(engine.snapshot().playing, true);
  engine.dispose();
});

test("the screen stays on for a song that was still loading when singing began", async () => {
  const { players, client } = setup();
  const asked = [];
  const engine = createTransport(client, assert.fail, () => {
    const player = {
      isLoaded: true, setMintScreenOn(on) { asked.push(on); },
      play() {}, pause() {}, release() {}, setPlaybackRate() {}, clearLockScreenControls() {},
      setActiveForLockScreen() {}, addListener() { return { remove() {} }; },
    };
    players.push(player);
    return player;
  }, () => "event");
  engine.controls.play([first]);
  engine.controls.screenOn(true);
  assert.deepEqual(asked, []);
  await tick();
  assert.deepEqual(asked, [true]);
  engine.dispose();
  assert.deepEqual(asked, [true, false]);
});

test("smart overlap trims silence, normalizes, and releases the outgoing song on seek", async t => {
  t.mock.timers.enable({ apis: ["Date", "setInterval"], now: 5000 });
  const { start, players, client } = setup();
  client.request = async () => ({ result: {
    version: 1, integratedLufs: -10, truePeakDbtp: -2, durationSec: 90,
    trailingSilenceSec: 1, leadingSilenceSec: 2, waveform: [.2, .2],
  } });
  const engine = start(), p = engine.controls;
  p.configure({ normalize: true, fadeMode: "smart", crossfade: 4 });
  p.play([first, second]);
  await tick();
  assert.ok(Math.abs(players[0].volume - .5) < .01);
  players[0].update(75);
  await tick();
  players[0].update(78);
  await tick();
  assert.equal(players[1].seek, 2);
  players[0].update(85);
  t.mock.timers.tick(2000);
  assert.equal(engine.snapshot().index, 1);
  assert.ok(Math.abs(players[0].volume - .354) < .01);
  assert.ok(Math.abs(players[1].volume - .354) < .01);
  p.seek(20);
  assert.ok(players[0].released);
  assert.ok(Math.abs(players[1].volume - .5) < .01);
  engine.dispose();
});

test("edits preserve the playing occurrence; resume is paused until explicitly started", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.play([first, second, first], 2);
  await tick();
  p.move(2, 1);
  p.remove(0);
  p.enqueue(first, true);
  p.configure({ shuffle: true, volume: 70 });
  p.configure({ shuffle: false });
  assert.equal(engine.snapshot().index, 0);
  assert.equal(players.length, 1);
  p.seek(23);
  engine.dispose();
  const restored = start();
  assert.equal(restored.snapshot().playing, false);
  assert.equal(restored.snapshot().duration, 90);
  assert.deepEqual(restored.snapshot().queue.map(item => item.id), ["a", "a", "b"]);
  assert.equal(players.length, 1);
  restored.controls.toggle();
  await tick();
  assert.equal(players[1].seek, 23);
  assert.equal(players[1].volume, .7);
  assert.equal(players[1].metadata.title, "First");
  restored.dispose();
});

test("late sources and finish events cannot interrupt a newer selection", async () => {
  const pending = Promise.withResolvers();
  const { start, players } = setup(track => track.id === "a" ? pending.promise : { uri: track.id });
  const engine = start(), p = engine.controls;
  p.play([first, second]);
  p.next();
  pending.resolve({ uri: "late" });
  await tick();
  assert.deepEqual(players.map(player => player.source.uri), ["b"]);
  p.configure({ repeat: 1 });
  const stale = players[0].update;
  stale.call(players[0], 90, true);
  await tick();
  assert.equal(players[0].source.uri, "b");
  p.configure({ repeat: 2 });
  stale.call(players[0], 90, true);
  assert.equal(engine.snapshot().index, 1);
  players[0].update(90, true);
  await tick();
  assert.equal(engine.snapshot().index, 0);
  engine.dispose();
});

test("history counts elapsed listening, not a seek or a disabled session", async t => {
  t.mock.timers.enable({ apis: ["Date"], now: 5000 });
  const { start, players, history } = setup();
  const engine = start(), p = engine.controls;
  p.play([first, second]);
  await tick();
  players[0].update(0);
  t.mock.timers.tick(2000);
  players[0].update(2);
  p.seek(85);
  players[0].update(85);
  p.next();
  await tick();
  p.configure({ history: false });
  players[0].update(0);
  t.mock.timers.tick(3000);
  players[0].update(3);
  p.clear();
  assert.equal(history.length, 1);
  assert.equal(history[0].path, "/api/music/history");
  assert.equal(history[0].body.listenedMs, 2000);
  assert.equal(history[0].body.completed, false);
  engine.dispose();
});

test("without fades one player flows from song to song, and a changed queue changes what it flows into", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls, lined = [];
  p.play([first, second, { ...first, id: "c", title: "Third" }]);
  await tick();
  players[0].setMintNext = source => lined.push(source?.uri ?? null);
  players[0].update(74);
  await tick();
  assert.deepEqual(lined, []);
  players[0].update(76);
  players[0].update(77);
  await tick();
  assert.deepEqual(lined, ["b"]);
  players[0].report({ isLoaded: true, playing: true, duration: 80, mintNext: true });
  const { index, position, playing, duration } = engine.snapshot();
  assert.deepEqual({ index, position, playing, duration }, { index: 1, position: 0, playing: true, duration: 90 });
  assert.equal(players[0].metadata.title, "Second");
  assert.equal(players.length, 1);
  assert.equal(players[0].replaced, undefined);
  players[0].update(80);
  await tick();
  assert.equal(lined.at(-1), "c");
  p.remove(2);
  assert.equal(lined.at(-1), null);
  p.enqueue(first);
  // Too late for the player to hear about: it already plays the removed song.
  players[0].report({ isLoaded: true, playing: true, duration: 80, mintNext: true });
  await tick();
  assert.equal(engine.snapshot().index, 2);
  assert.equal(players[0].source.uri, "a");
  players[0].update(80);
  await tick();
  assert.equal(lined.at(-1), null, "the last song has nothing to flow into");
  engine.dispose();
});

test("where one player can't hold two songs, the next waits in a second one and starts at the end", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.play([first, second]);
  await tick();
  players[0].update(80);
  await tick();
  assert.equal(players[1].source.uri, "b");
  assert.equal(players[1].playing, false);
  players[0].update(90, true);
  assert.equal(engine.snapshot().index, 1);
  assert.ok(players[1].playing && players[0].released);
  assert.equal(players[1].volume, 1);
  p.seek(0);
  assert.ok(!players[1].released);
  engine.dispose();
});

test("the lock screen can be lent to another device's song and comes back with this phone's", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.lendLockScreen(true);
  p.play([first]);
  await tick();
  p.lendLockScreen(true);
  assert.ok(players[0].cleared && !players[0].released);
  players[0].metadata = undefined;
  p.lendLockScreen(false);
  assert.equal(players[0].metadata.title, "First");
  engine.dispose();
});

test("a skip carries the same player and lock screen to the next song", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.play([first, second]);
  await tick();
  p.next();
  assert.equal(players[0].metadata.title, "Second", "the new title shows before the song loads");
  assert.equal(engine.snapshot().playing, true);
  await tick();
  assert.equal(players.length, 1);
  assert.equal(players[0].source.uri, "b");
  assert.equal(players[0].volume, 1);
  assert.ok(players[0].playing && !players[0].cleared && !players[0].released);
  p.clear();
  assert.ok(players[0].cleared && players[0].released);
});

test("a sleep timer fades and stops behind the lock screen, where timers are held back", async t => {
  t.mock.timers.enable({ apis: ["Date"] });
  const { start, players } = setup();
  const engine = start();
  engine.controls.play([first, second]);
  await tick();
  engine.controls.sleep(15);
  t.mock.timers.tick(895000);
  players[0].update(40);
  assert.ok(Math.abs(players[0].volume - .5) < .01);
  t.mock.timers.tick(5000);
  players[0].update(45);
  assert.deepEqual([players[0].playing, players[0].volume], [false, 1]);
  assert.deepEqual([engine.snapshot().playing, engine.snapshot().sleepAt, engine.snapshot().slept], [false, null, true]);
  engine.controls.toggle();
  assert.equal(engine.snapshot().slept, undefined);
  players[0].update(46);
  assert.equal(players[0].playing, true, "an old timer does not stop it again");
  engine.dispose();
});

test("Play on the lock screen after the sleep timer counts as the listener's own", async t => {
  t.mock.timers.enable({ apis: ["Date"] });
  const { start, players } = setup();
  const engine = start();
  engine.controls.play([first, second]);
  await tick();
  engine.controls.sleep(15);
  t.mock.timers.tick(900000);
  players[0].update(40);
  assert.equal(engine.snapshot().slept, true);
  // The phone starts the player itself; only its report says so.
  players[0].playing = true;
  players[0].update(41);
  assert.deepEqual([engine.snapshot().playing, engine.snapshot().slept], [true, undefined]);
  engine.dispose();
});

test("End of this song stops there, with the next song waiting", async () => {
  const { start, players } = setup();
  const engine = start();
  engine.controls.play([first, second]);
  await tick();
  engine.controls.configure({ fadeMode: "fixed", crossfade: 5 });
  engine.controls.sleep(-1);
  players[0].update(88);
  await tick();
  assert.equal(players.length, 1, "no crossfade into the next song");
  players[0].update(90, true);
  await tick();
  const { playing, position, slept, sleepAt, index } = engine.snapshot();
  assert.deepEqual([index, playing, position, slept, sleepAt], [1, false, 0, true, null]);
  assert.ok(players.every(player => !player.playing));
  engine.controls.toggle();
  await tick();
  assert.equal(players.at(-1).source.uri, "b");
  assert.equal(players.at(-1).playing, true);
  engine.dispose();
});

test("the last song's late reports don't start or finish the next, and a pause while loading holds", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.play([first, second, first]);
  await tick();
  const player = players[0], seen = [];
  const listen = player.addListener;
  player.addListener = function (name, fn) { if (name === "playbackStatusUpdate") seen.push(fn); return listen.call(this, name, fn); };
  player.replace = function (source) { this.source = source; this.isLoaded = false; };
  Object.defineProperty(player, "paused", { get() { return !this.playing; } });
  p.next();
  await tick();
  const report = seen.at(-1), status = { isLoaded: true, currentTime: 90, playing: true, duration: 90, didJustFinish: true };
  report(status);
  assert.equal(engine.snapshot().index, 1);
  assert.equal(engine.snapshot().loading, true);
  p.toggle();
  assert.equal(engine.snapshot().playing, false);
  report({ ...status, isLoaded: false, isBuffering: true, didJustFinish: false, currentTime: 0 });
  player.isLoaded = true;
  report({ ...status, didJustFinish: false, currentTime: 0, playing: false });
  assert.equal(engine.snapshot().loading, false);
  assert.equal(engine.snapshot().playing, false);
  assert.equal(player.playing, false);
  engine.dispose();
});

test("a Jam's songs play on natively, without repeat, crossfade or speed, and its queue can change mid-song", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.configure({ repeat: 1, crossfade: 8, fadeMode: "fixed", speed: 1.5 });
  const rates = [];
  p.follow([{ ...first, entryId: 1 }, { ...second, entryId: 2 }], { position: 30, playing: true });
  await tick();
  players[0].setPlaybackRate = rate => rates.push(rate);
  assert.equal(players[0].seek, 30);
  players[0].update(85);
  await tick();
  assert.equal(players.length, 1);
  // Someone puts another song in between.
  p.follow([{ ...first, entryId: 1 }, { ...first, entryId: 3 }, { ...second, entryId: 2 }]);
  assert.equal(engine.snapshot().position, 85);
  assert.equal(players[0].replaced, undefined);
  players[0].update(90, true);
  await tick();
  assert.equal(engine.snapshot().queue[engine.snapshot().index].entryId, 3);
  assert.equal(players[0].replaced, 1);
  players[0].update(0);
  players[0].update(90, true);
  await tick();
  assert.equal(players[0].source.uri, "b");
  assert.ok(rates.every(rate => rate === 1));
  p.follow(null);
  assert.equal(rates.at(-1), 1.5);
  engine.dispose();
});

test("clearing upcoming songs keeps the current one playing and the order behind shuffle", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.play([first, second, { ...first, id: "third" }, { ...second, id: "fourth" }], 2);
  await tick();
  p.move(0, 1);
  p.configure({ shuffle: true });
  p.clearUpcoming();
  assert.deepEqual(engine.snapshot().queue.map(item => [item.id, item.order]), [[second.id, 0], [first.id, 1], ["third", 2]]);
  assert.equal(engine.snapshot().index, 2);
  // Undo puts them back behind the song that plays, ahead of anything added since.
  p.enqueue({ ...first, id: "later" });
  p.restore([second, first]);
  assert.deepEqual(engine.snapshot().queue.map(item => item.id), [second.id, first.id, "third", second.id, first.id, "later"]);
  assert.equal(engine.snapshot().index, 2);
  assert.equal(players.length, 1);
  engine.dispose();
});

test("Mix it keeps the song playing, gives way to a new queue and is undone by shuffle", async () => {
  const { start, players, notices, client } = setup();
  const engine = start(), p = engine.controls;
  const ids = () => engine.snapshot().queue.map(item => item.id);
  let answer;
  client.request = (path, method, body) => path === "/api/player/djx/order"
    ? new Promise((resolve, reject) => { answer = { resolve: () => resolve({ ids: [body.ids[0], ...body.ids.slice(1).reverse()] }), reject }; }) : Promise.resolve();
  const list = ["w", "x", "y", "z"].map(id => ({ ...first, id }));
  p.play(list);
  await tick();
  const mixing = p.mix();
  p.remove(1);
  answer.resolve();
  await mixing;
  assert.deepEqual(ids(), ["w", "z", "y"]);
  assert.equal(players.length, 1);
  p.configure({ shuffle: false });
  assert.deepEqual(ids(), ["w", "y", "z"]);

  const whole = p.mix(list);
  assert.equal(engine.snapshot().shuffle, true);
  assert.deepEqual(ids().sort(), ["w", "x", "y", "z"]);
  p.play([second, first]);
  answer.resolve();
  await whole;
  assert.deepEqual(ids().sort(), [first.id, second.id].sort());

  p.play(list);
  const failed = p.mix();
  answer.reject(new Error("offline"));
  await failed;
  assert.equal(ids().length, 4);
  assert.match(notices.at(-1), /mix these songs/);
  engine.dispose();
});

test("a changed queue is swapped around the playing song without reloading it", async () => {
  const { start, players } = setup();
  const engine = start(), p = engine.controls;
  p.play([first, second]);
  await tick();
  p.replace([{ ...second, id: "added" }, first], 1);
  await tick();
  assert.deepEqual(engine.snapshot().queue.map(item => item.id), ["added", first.id]);
  assert.equal(engine.snapshot().index, 1);
  assert.equal(players.length, 1);
  assert.equal(players[0].source.uri, first.id);
  // The answer still points at the song before the one that plays by now.
  p.replace([{ ...second, id: "added" }, first, second], 0);
  assert.equal(engine.snapshot().index, 1);
  assert.equal(players.length, 1);
  engine.dispose();
});

test("headphones or the car disconnecting pauses the song, also between two songs", async () => {
  const { start, players } = setup();
  const engine = start(undefined, true, () => {}), p = engine.controls;
  p.play([first, second]);
  await tick();
  const player = players[0];
  player.remote("pause");
  assert.equal(engine.snapshot().playing, false);
  assert.equal(player.playing, false);
  player.remote("pause");
  assert.equal(player.playing, false, "a second signal must not start it again");
  p.toggle();
  p.next();
  player.remote("pause");
  await tick();
  assert.equal(engine.snapshot().index, 1);
  assert.equal(engine.snapshot().playing, false);
  assert.equal(player.playing, false);
  engine.dispose();
});

test("the widget's play button pauses and carries on with the song", async () => {
  const { start, players } = setup();
  const engine = start(undefined, true, () => {});
  engine.controls.play([first]);
  await tick();
  players[0].remote("toggle");
  assert.equal(engine.snapshot().playing, false);
  players[0].remote("toggle");
  assert.equal(engine.snapshot().playing, true);
  assert.equal(players.length, 1);
  engine.dispose();
});

const four = ["a", "b", "c", "d"].map(id => ({ ...first, id, title: id.toUpperCase() }));
const broke = { playbackState: "idle" };
/** Loading starts, then Android gives up. */
const crash = player => { player.report({ isBuffering: true }); player.report(broke); };

test("a broken song is tried again from its position, then skipped, and the lock screen stays up", async () => {
  const { start, players, notices, history } = setup();
  const engine = start(), p = engine.controls;
  p.play(four);
  await tick();
  const [player] = players;
  player.update(40);
  crash(player);
  assert.equal(engine.snapshot().playing, true);
  await tick();
  assert.equal(engine.snapshot().index, 0);
  assert.equal(player.seek, 40);
  assert.deepEqual(notices, []);
  crash(player);
  await tick();
  assert.equal(engine.snapshot().index, 1);
  assert.equal(player.source.uri, "b");
  assert.equal(players.length, 1);
  assert.ok(!player.cleared);
  assert.deepEqual(notices, ["Couldn’t play A. Skipped."]);
  assert.equal(history.length, 0);
  engine.dispose();
});

test("three broken songs in a row stop where the trouble began; a song that plays clears the count", async () => {
  const { start, players, notices } = setup();
  const engine = start(), p = engine.controls;
  p.play(four);
  await tick();
  const [player] = players;
  async function breakSong() {
    for (let i = 0; i < 2; i++) { crash(player); await tick(); }
  }
  player.update(20);
  await breakSong();
  await breakSong();
  player.update(5);
  await breakSong();
  assert.equal(engine.snapshot().index, 3, "real playback between them clears the count");
  p.select(0);
  await tick();
  player.update(20);
  for (let i = 0; i < 3; i++) await breakSong();
  assert.equal(engine.snapshot().playing, false);
  assert.equal(engine.snapshot().index, 0);
  assert.equal(engine.snapshot().position, 20);
  assert.match(notices.at(-1), /Playback stopped/);
  assert.ok(player.released);
  p.toggle();
  await tick();
  assert.equal(players[1].source.uri, "a");
  assert.equal(players[1].seek, 20);
  engine.dispose();
});

test("a reused player's old failure is ignored, and a song that breaks while paused stays quiet", async () => {
  const { start, players, notices } = setup();
  const engine = start(), p = engine.controls;
  p.play(four);
  await tick();
  const [player] = players;
  player.replace = function (source) { this.source = source; this.isLoaded = false; };
  p.next();
  await tick();
  player.report(broke);
  await tick();
  assert.equal(player.source.uri, "b");
  player.report({ isBuffering: true });
  player.report(broke);
  await tick();
  assert.equal(engine.snapshot().index, 1);
  assert.equal(engine.snapshot().loading, true);
  p.toggle();
  player.report({ isBuffering: true });
  player.report(broke);
  await tick();
  assert.equal(engine.snapshot().playing, false);
  assert.equal(engine.snapshot().loading, false);
  assert.equal(engine.snapshot().index, 1);
  assert.deepEqual(notices, []);
  engine.dispose();
});

test("a one-song repeat that is broken stops instead of looping", async () => {
  const { start, players, notices } = setup();
  const engine = start(), p = engine.controls;
  p.configure({ repeat: 2 });
  p.play([first]);
  await tick();
  for (let i = 0; i < 2; i++) { crash(players[0]); await tick(); }
  assert.equal(engine.snapshot().playing, false);
  assert.deepEqual(notices, ["Couldn’t play First."]);
  engine.dispose();
});

test("offline, the queue goes on with the next downloaded song, but a picked song only says why", async () => {
  let offline = false;
  const { start, players, notices, client } = setup(async track => {
    if (offline && track.id !== "d") throw new Error("Choose a downloaded song while offline.");
    return { uri: track.id };
  });
  client.offline = () => offline;
  client.write("downloads", [four[3]]);
  const engine = start(), p = engine.controls;
  p.play(four);
  await tick();
  players[0].update(40);
  offline = true;
  players[0].report(broke);
  await tick();
  await tick();
  assert.equal(engine.snapshot().index, 3);
  assert.equal(engine.snapshot().playing, true);
  assert.deepEqual(notices, []);
  p.select(1);
  await tick();
  assert.equal(engine.snapshot().index, 1);
  assert.equal(engine.snapshot().playing, false);
  assert.deepEqual(notices, ["Choose a downloaded song while offline."]);
  client.write("downloads", []);
  p.next();
  await tick();
  assert.equal(engine.snapshot().index, 2);
  assert.equal(engine.snapshot().playing, false);
  engine.dispose();
});

test("trouble that doesn't stop the music is marked quiet", async () => {
  const { client } = setup();
  const notices = [];
  const engine = createTransport(client, (text, quiet = false) => notices.push([text, quiet]), source => {
    return {
      source, isLoaded: true, addListener: () => ({ remove() {} }),
      play() {}, pause() {}, release() {}, setPlaybackRate() {}, clearLockScreenControls() {},
      setActiveForLockScreen() { throw new Error("no service"); }, setMintDsp() { throw new Error("no chain"); },
    };
  }, () => "event");
  engine.controls.play([first]);
  await tick();
  assert.equal(engine.snapshot().playing, true);
  assert.equal(notices.length, 2);
  assert.ok(notices.every(([, quiet]) => quiet));
  engine.dispose();
});

test("autoplay carries on with similar songs, once, and leaves repeats, Jams and an off switch alone", async () => {
  const { start, client } = setup();
  const asked = [];
  let similar = ["a", "c", "d", "e", "f"];
  client.fetch = async path => {
    asked.push(new URL(path, client.server).searchParams.get("seed"));
    return { ok: !!similar, json: async () => ({ items: similar.map(id => ({ item: { ...first, id } })) }) };
  };
  const engine = start(), p = engine.controls;
  const queue = () => engine.snapshot().queue.map(track => track.id).join("");
  p.play([first, second, { ...first, id: "z" }]);
  await tick();
  assert.deepEqual(asked, []);
  p.next();
  await tick();
  assert.deepEqual(asked, ["z"]);
  assert.equal(queue(), "abzcde");
  assert.equal(engine.snapshot().index, 1);

  p.configure({ autoplay: false });
  p.play([first]);
  await tick();
  assert.equal(queue(), "a");
  p.configure({ repeat: 2 });
  p.configure({ autoplay: true });
  await tick();
  assert.equal(queue(), "a");
  p.holdAutoplay(true);
  p.configure({ repeat: 0 });
  await tick();
  assert.equal(queue(), "a");
  p.holdAutoplay(false);
  await tick();
  assert.equal(queue(), "acde");

  // A failed look-up isn't repeated several times a second, and the queue just ends.
  similar = undefined;
  const before = asked.length;
  p.play([second]);
  await tick();
  p.configure({ volume: 50 });
  await tick();
  assert.equal(asked.length, before + 1);
  assert.equal(queue(), "b");
  engine.dispose();
});

test("autoplay asks again when a lost connection left its question unanswered", async t => {
  t.mock.timers.enable({ apis: ["Date"] });
  const { start, players, client } = setup();
  const answers = [];
  client.fetch = () => new Promise(resolve => answers.push(id => resolve({ ok: true, json: async () => ({ items: [{ item: { ...first, id } }] }) })));
  const engine = start();
  engine.controls.play([first]);
  await tick();
  players[0].update(5);
  assert.equal(answers.length, 1);
  t.mock.timers.tick(31000);
  players[0].update(36);
  assert.equal(answers.length, 2);
  answers[1]("y");
  await tick();
  answers[0]("x");
  await tick();
  assert.deepEqual(engine.snapshot().queue.map(track => track.id), ["a", "y"]);
  engine.dispose();
});

test("autoplay songs for an old queue never land in a new one, or while offline", async () => {
  const { start, client } = setup();
  const answers = [];
  client.fetch = () => new Promise(resolve => answers.push(ids => resolve({ ok: true, json: async () => ({ items: ids.map(id => ({ item: { ...first, id } })) }) })));
  const engine = start(), p = engine.controls;
  p.play([first]);
  p.play([second]);
  answers[0](["x"]);
  await tick();
  assert.deepEqual(engine.snapshot().queue.map(track => track.id), ["b"]);
  answers[1](["y", "z"]);
  await tick();
  assert.deepEqual(engine.snapshot().queue.map(track => track.id), ["b", "y", "z"]);
  client.offline = () => true;
  p.next();
  await tick();
  assert.equal(answers.length, 2);
  engine.dispose();
});

test("the next two songs are prepared once a song is under way, and play on when the signal goes", async () => {
  let offline = false;
  const asked = [];
  const { start, players, client, notices } = setup(async (track, again) => {
    asked.push([track.id, again]);
    if (offline && track.id !== "b") throw new Error("Choose a downloaded song while offline.");
    return { uri: track.id };
  });
  const prepared = [];
  client.offline = () => offline;
  client.prepare = (songs, playing) => prepared.push(`${playing.id}:${songs.map(song => song.id).join("")}`);
  client.prepared = track => track.id === "b";
  const engine = start(), p = engine.controls;
  p.play(four);
  await tick();
  players[0].update(5);
  assert.deepEqual(prepared, []);
  players[0].update(11);
  players[0].update(12);
  assert.deepEqual(prepared, ["a:bc"]);
  p.move(1, 3);
  players[0].update(13);
  p.configure({ repeat: 1 });
  players[0].update(14);
  assert.deepEqual(prepared, ["a:bc", "a:cd", "a:"]);
  p.configure({ repeat: 2 });
  p.move(3, 1);
  // The current song breaks off in a tunnel: it can't be had again, so the prepared one follows.
  offline = true;
  crash(players[0]);
  await tick();
  await tick();
  assert.deepEqual(asked, [["a", false], ["a", true], ["b", false]]);
  assert.equal(engine.snapshot().queue[engine.snapshot().index].id, "b");
  assert.equal(engine.snapshot().playing, true);
  assert.deepEqual(notices, []);
  engine.dispose();
});

test("autoplay leaves a Jam's queue alone", async () => {
  const { start, client } = setup();
  let asked = 0;
  client.fetch = async () => { asked++; return { ok: false }; };
  const engine = start(), p = engine.controls;
  p.follow([first], { position: 0, playing: true });
  await tick();
  assert.equal(asked, 0);
  engine.dispose();
});

test("a replaced queue can be taken up again where it was, also after a Jam, but not a stray tap", async t => {
  t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  const { start, players, client } = setup();
  const engine = start(), p = engine.controls, state = engine.snapshot;
  p.play([first, second], 1);
  await tick();
  players[0].update(12);
  assert.equal(state().earlier, undefined);
  t.mock.timers.tick(60000);
  p.play([first]);
  t.mock.timers.tick(5000);
  p.play([{ ...first, id: "c" }]);
  assert.equal(state().earlier.id, "b");
  p.goBack();
  await tick();
  assert.deepEqual([state().queue.length, state().index, state().position, state().playing], [2, 1, 12, true]);
  assert.equal(players[0].seek, 12);
  assert.equal(state().earlier, undefined);
  t.mock.timers.tick(60000);
  p.follow([{ ...first, id: "jam" }], { position: 0, playing: true });
  t.mock.timers.tick(60000);
  p.goBack();
  assert.equal(state().queue[0].id, "jam");
  p.follow(null);
  p.clear();
  assert.equal(state().earlier.id, "b");
  assert.equal(client.read("player:https://example.invalid:listener").earlier, undefined);
  p.goBack();
  assert.equal(state().queue[state().index].id, "b");
  assert.equal(state().earlier, undefined);
  // Playing along leaves the other device's songs behind; they never take the place of the own queue.
  t.mock.timers.tick(60000);
  p.follow([{ ...first, id: "along" }], { position: 0, playing: true }, false);
  t.mock.timers.tick(60000);
  p.follow(null);
  p.play([first]);
  assert.equal(state().earlier.id, "b");
});

test("each pair of headphones brings back its own sound, and the phone keeps its own", async () => {
  const { start, players } = setup();
  let output;
  let engine = start(undefined, true, () => false, () => output);
  const tone = () => engine.snapshot().tone.bands[0];
  const set = db => engine.controls.configure({ tone: { ...engine.snapshot().tone, enabled: true, bands: [db, ...Array(9).fill(0)] } });
  set(1);
  engine.controls.play([first]);
  await tick();
  const applied = [];
  players[0].setMintDsp = json => applied.push(JSON.parse(json).bands[0]);
  output = { id: "wireless:Buds", name: "Buds" };
  players[0].remote("output");
  // New headphones start with the phone's sound.
  assert.equal(engine.snapshot().output.name, "Buds");
  assert.equal(tone(), 1);
  set(5);
  output = { id: "wireless:Car", name: "Car" };
  players[0].remote("output");
  assert.equal(tone(), 1);
  output = { id: "wireless:Buds", name: "Buds" };
  players[0].remote("output");
  assert.equal(tone(), 5);
  assert.deepEqual(applied, [5, 1, 5]);
  engine.dispose();
  // Mint starts again after the headphones went away, and they come back.
  output = undefined;
  engine = start(undefined, true, () => false, () => output);
  assert.equal(tone(), 1);
  assert.equal(engine.snapshot().output, undefined);
  output = { id: "wireless:Buds", name: "Buds" };
  engine.checkOutput();
  assert.equal(tone(), 5);
  engine.dispose();
});

test("the one sound from before outputs were remembered stays the phone's own", () => {
  const { start, client } = setup();
  const engine = start();
  engine.controls.configure({ tone: { ...engine.snapshot().tone, mono: true } });
  engine.persist();
  client.write("player:https://example.invalid:listener:sounds", undefined);
  const later = start(undefined, true, () => false, () => ({ id: "wired:Headphones", name: "Headphones" }));
  assert.equal(later.snapshot().tone.mono, true);
});

test("playing along with another device bends the speed and leaves history to that device", async () => {
  const { start, players, history } = setup();
  const engine = start(), p = engine.controls;
  p.follow([first, second], { position: 30, playing: true }, false);
  await tick();
  const rates = [];
  players[0].setPlaybackRate = rate => rates.push(rate);
  players[0].update(31);
  assert.ok(engine.snapshot().at);
  p.bend(1.02);
  for (let i = 32; i < 60; i++) players[0].update(i);
  p.follow(null);
  p.clear();
  assert.deepEqual(rates, [1.02, 1]);
  assert.equal(history.filter(item => item.path.endsWith("history")).length, 0);
  engine.dispose();
});

test("a list plays at once from the songs that are there, and the rest joins behind without a restart", async () => {
  const { start, players } = setup();
  const engine = start(), third = { ...first, id: "c", title: "Third" }, { controls } = engine;
  let arrive;
  controls.play([first, second], 1, 0, undefined, new Promise(done => { arrive = done; }));
  await tick();
  assert.equal(engine.snapshot().queue.length, 2);
  arrive([first, second, third]);
  await tick(); await tick();
  assert.deepEqual(engine.snapshot().queue.map(track => track.id), ["a", "b", "c"]);
  assert.equal(engine.snapshot().index, 1);
  assert.equal(players.filter(player => player.playing).length, 1);

  // With shuffle on, what was heard stays and nothing comes twice.
  controls.play([first, second], 1, 0, true, Promise.resolve([first, second, third]));
  await tick(); await tick(); await tick();
  const ids = engine.snapshot().queue.map(track => track.id);
  assert.equal(ids[0], "b");
  assert.deepEqual([...ids].sort(), ["a", "b", "c"]);

  // Another list was chosen meanwhile, so the late songs stay away.
  controls.play([first], 0, 0, false, new Promise(done => { arrive = done; }));
  await tick();
  controls.play([second]);
  arrive([first, third]);
  await tick(); await tick();
  assert.deepEqual(engine.snapshot().queue.map(track => track.id), ["b"]);
  engine.dispose();
});
