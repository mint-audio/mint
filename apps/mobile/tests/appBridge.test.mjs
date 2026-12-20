import assert from "node:assert/strict";
import { test } from "node:test";
import { askScript, createShadow, readMessage, staysInside } from "../src/features/apps/bridge.ts";

const mix = (change = {}) => ({ feature: "mix", page: "mix", id: "m", file: "mixes/m/sound/1.m4a", title: "Party mix", length: 300, playing: true, song: { title: "One", artist: "A", art: "/a" }, ...change });
function setup() {
  let time = 0;
  const asked = [], calls = [], told = {};
  const player = { currentTime: 0, volume: 1, play: () => calls.push("play"), pause: () => calls.push("pause"), remove: () => calls.push("remove"), clearLockScreenControls() {},
    seekTo(at) { calls.push(`seek ${at}`); this.currentTime = at; return Promise.resolve(); }, setActiveForLockScreen: (_, { title }) => calls.push(`lock ${title}`), addListener: (name, fn) => { told[name] = fn; } };
  const shadow = createShadow({ pluginFile: (feature, path) => ({ uri: `${feature}/${path}` }), url: path => path }, () => player, ask => asked.push(ask), () => time);
  return { shadow, player, asked, calls, told, at: (now, status) => { time = now; told.playbackStatusUpdate({ playing: true, currentTime: now, ...status }); }, wait: now => { time = now; } };
}

test("a mix gets the lock screen without being heard twice", () => {
  const { shadow, player, calls } = setup();
  shadow.tell(mix(), 0);
  assert.equal(player.volume, 0);
  assert.deepEqual(calls, ["lock One", "play"]);
  shadow.tell(mix({ song: { title: "Two", artist: "B", art: "" } }), 0.5);
  assert.deepEqual(calls.slice(2), ["lock Two"]);
  shadow.tell(mix({ song: { title: "Two", artist: "B", art: "" } }), 60);
  assert.equal(calls.at(-1), "seek 60");
  shadow.tell(null, 0);
  assert.equal(calls.at(-1), "remove");
});

test("the phone's own buttons reach the studio, and its own moves don't come back", () => {
  const { shadow, asked, told, at } = setup();
  shadow.tell(mix(), 0);
  at(0.2, { playing: false, currentTime: 0 });
  at(2); at(2.5);
  // Slow loading isn't somebody moving it.
  at(8, { currentTime: 2.6 });
  assert.deepEqual(asked, []);
  at(8.5, { currentTime: 90 });
  assert.deepEqual(asked, [{ seek: 90 }]);
  at(9, { playing: false, currentTime: 90.5 });
  assert.deepEqual(asked.at(-1), { do: "pause" });
  told.mintRemote({ command: "next" });
  told.mintRemote({ command: "toggle" });
  assert.deepEqual(asked.slice(-2), [{ do: "next" }, { do: "play" }]);
});

test("sound without a file leaves the lock screen alone", () => {
  const { shadow, calls } = setup();
  shadow.tell(mix({ file: undefined }), 0);
  assert.deepEqual(calls, []);
});

test("only pages of plugins open inside the app", () => {
  const server = "https://mint.example";
  for (const path of ["/app/mix", "/app/mix/1", "/app/plugin/karaoke/page", "/app/plugin/a/b/c", "/app/mix/~app/0a/index.html", "/api/features/mix/app/0a/index.html", "/api/app-auth/studio", "/api/app-auth/studio?to=%2Fapp%2Fmix"]) assert.ok(staysInside(server, server + path));
  for (const address of [`${server}/app`, `${server}/app/mixed`, `${server}/app/manage`, `${server}/app/plugin/a`, `${server}/app/plugin/../manage`, `${server}/api/features/mix/call/mixes`, "https://evil.example/app/mix", "https://mint.example.evil.example/app/mix", "javascript:alert(1)", ""]) assert.ok(!staysInside(server, address), address);
});

test("what is asked can't end the script it is in", () => {
  const script = askScript({ tap: { feature: "mix", tap: { action: "mix", page: "mix", about: { kind: "queue", title: "</script>\u2028\"; alert(1) //" } } } });
  assert.ok(!script.includes("<") && !script.includes("\u2028"));
  let heard;
  new Function("window", script)({ mintMix: ask => { heard = ask; } });
  assert.equal(heard.tap.tap.about.title, "</script>\u2028\"; alert(1) //");
  assert.deepEqual(readMessage("not json"), {});
});
