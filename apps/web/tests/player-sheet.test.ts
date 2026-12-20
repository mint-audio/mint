import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import * as React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { NowPlaying } from "../src/components/app/now-playing";
import { LyricsOverlay } from "../src/components/app/player-panels";
import { changeLook } from "@/lib/look";
import type { SongShape } from "@mint/client/song-shape";
import { PlaybackControls, SeekControl } from "../src/components/app/player-controls";
import { RealtimeProvider } from "../src/components/realtime";
import { ToastProvider } from "../src/components/ui/toast";
import type { PlayerState } from "../src/lib/player-protocol";
import {
  playerSheetArtworkOrigin,
  playerSheetDestination,
  playerSheetProgress,
  playerSheetReleaseVelocity,
  resistPlayerSheetProgress,
  stepPlayerSheetSpring,
} from "../src/components/app/player-sheet-gesture";

function renderPlayerElement(element: React.ReactElement) {
  return renderToStaticMarkup(React.createElement(RealtimeProvider,
    { enabled: false, children: React.createElement(ToastProvider, null, element) }));
}

function renderPlayer(state: PlayerState, panel: "queue" | "lyrics" | null = null) {
  const noop = () => undefined;
  return renderPlayerElement(React.createElement(NowPlaying, {
    state, ready: true, command: async () => true, panel, setPanel: noop, interactive: true, devicesEnabled: false,
    onCollapse: noop, onPointerDown: noop, onPointerMove: noop, onPointerUp: noop, onPointerCancel: noop,
    onLostPointerCapture: noop, onClickCapture: noop, onMore: noop,
  }));
}

test("expanded player prioritizes the song with one persistent control set and opt-in panels", () => {
  const state: PlayerState = { playing: true, track: { id: "00000000-0000-4000-8000-000000000001", title: "A long fictional song title", artist: "Glass Garden", album: "After the Rain", type: "track", thumb: "/api/artwork/demo" },
    time: 30000, duration: 180000, volume: 65, shuffle: false, repeat: 0, queue: [], queueTotal: 0, queueOffset: 0 };
  const html = renderPlayer(state);
  assert.match(html, /artwork-atmosphere-page/);
  assert.match(html, /A long fictional song title/);
  assert.match(html, /Glass Garden/);
  assert.equal((html.match(/aria-label="Pause"/g) ?? []).length, 1);
  assert.equal((html.match(/aria-label="Seek"/g) ?? []).length, 1);
  assert.equal((html.match(/aria-label="Volume"/g) ?? []).length, 1);
  assert.match(html, /aria-label="Playback and sound settings"/);
  assert.match(html, /aria-label="More options for A long fictional song title"/);
  assert.match(html, /id="listening-queue"[^>]*aria-selected="false"[^>]*tabindex="0"/);
  assert.doesNotMatch(html, /data-panel-open|aria-label="Close queue and lyrics"/);
  const queue = renderPlayer(state, "queue");
  assert.match(queue, /data-panel-open="true"/);
  assert.match(queue, /aria-label="Close queue and lyrics"/);
  assert.match(queue, /id="listening-queue"[^>]*aria-selected="true"/);
});

test("full-screen lyrics omit song identity but retain dismissal, artwork and playback controls", () => {
  const state: PlayerState = { playing: true, track: { id: "00000000-0000-4000-8000-000000000001", title: "A fictional title absent from lyrics chrome", artist: "The Fictional Artist", type: "track", thumb: "/api/artwork/demo" },
    time: 30000, duration: 180000, volume: 65, shuffle: false, repeat: 0, queue: [], queueTotal: 0, queueOffset: 0 };
  const command = async () => true;
  const html = renderPlayerElement(React.createElement(LyricsOverlay, {
    state, command, close: () => undefined,
    controls: React.createElement(React.Fragment, null,
      React.createElement(SeekControl, { state, ready: true, command }),
      React.createElement(PlaybackControls, { state, ready: true, command })),
  }));
  assert.match(html, /<dialog[^>]*aria-label="Lyrics"[^>]*class="lyrics-overlay"/);
  assert.match(html, /aria-label="Close lyrics"/);
  assert.doesNotMatch(html, /A fictional title absent from lyrics chrome|The Fictional Artist/);
  assert.match(html, /artwork-atmosphere/);
  assert.match(html, /aria-label="Lyrics playback controls"/);
  assert.equal((html.match(/aria-label="Seek"/g) ?? []).length, 1);
  assert.equal((html.match(/aria-label="Pause"/g) ?? []).length, 1);
});

test("the seek bar is plain unless asked for the song's parts and a Chorus button, and then only where Mint knows them", () => {
  const track = { id: "00000000-0000-4000-8000-000000000001", title: "Fictional", type: "track" as const };
  const state: PlayerState = { playing: true, track, time: 30000, duration: 100000, volume: 65, shuffle: false, repeat: 0, queue: [], queueTotal: 0, queueOffset: 0 };
  const draw = (shape: SongShape | null, duration = state.duration) => renderPlayerElement(React.createElement(SeekControl, { state: { ...state, duration }, ready: true, command: async () => true, stacked: true, shape }));
  const shape: SongShape = { bands: [{ from: 0, to: 0.4, color: "#8fa8ff" }, { from: 0.4, to: 1, color: "#ff8ac4" }], jump: { label: "Chorus", starts: [40] }, beats: [] };
  assert.doesNotMatch(draw(shape), /--seek-map|chorus/);
  changeLook({ songParts: true, chorusButton: true });
  assert.match(draw(shape), /--seek-map:linear-gradient\(to right, #8fa8ff99 0\.00% 40\.00%, #ff8ac499 40\.00% 100\.00%\)/);
  assert.match(draw(shape), /aria-label="Skip to the chorus"/);
  assert.match(draw({ ...shape, jump: { label: "Best bit", starts: [40] } }), /aria-label="Skip to the best bit"[^>]*>Best bit</);
  for (const plain of [draw(null), draw(shape, 0), draw({ ...shape, bands: [], jump: null })]) assert.doesNotMatch(plain, /--seek-map|chorus/);
  changeLook({ songParts: false, chorusButton: false });
});

test("empty expanded player remains neutral and offers a listening destination", () => {
  const html = renderPlayer({ playing: false, track: null, time: 0, duration: 0, volume: 65, shuffle: false, repeat: 0, queue: [], queueTotal: 0, queueOffset: 0 });
  assert.match(html, /Nothing playing/);
  assert.match(html, /Browse music/);
  assert.doesNotMatch(html, /<img|aria-label="Seek"|aria-label="Volume"/);
});

test("artwork starts at the mini-player position and reaches its expanded position", () => {
  const origin = playerSheetArtworkOrigin(
    { x: 24, y: 680, width: 48, height: 48 },
    { x: 180, y: 140, width: 360, height: 360 },
    620,
  );
  assert.deepEqual(origin, { x: -156, y: -80, scale: 48 / 360 });
  for (const progress of [0, 0.1, 0.5, 0.9, 1]) {
    const localTop = 140 + origin.y * (1 - progress);
    const screenTop = localTop + 620 * (1 - progress);
    const screenLeft = 180 + origin.x * (1 - progress);
    const size = 360 * (origin.scale + (1 - origin.scale) * progress);
    assert.ok(localTop >= 0, "moving cover stays within the outer sheet");
    assert.ok(Math.abs(screenTop - (680 + (140 - 680) * progress)) < 0.001);
    assert.ok(Math.abs(screenLeft - (24 + (180 - 24) * progress)) < 0.001);
    assert.ok(Math.abs(size - (48 + (360 - 48) * progress)) < 0.001);
  }
});

test("moving artwork is outside clipped content and only one cover is visible", () => {
  const sheet = readFileSync(new URL("../src/components/app/now-playing.tsx", import.meta.url), "utf8");
  const styles = readFileSync(new URL("../src/browser/globals.css", import.meta.url), "utf8");
  assert.match(sheet, /className="player-transition-artwork player-drag-region" data-player-drag-region aria-hidden>[\s\S]*?<\/div>}\s*<div className="player-sheet-content"/);
  assert.match(styles, /\.player-transition-artwork\s*\{[^}]*position: absolute;[^}]*visibility: hidden;[^}]*transform:/);
  assert.doesNotMatch(styles, /\.player-transition-artwork\s*\{[^}]*pointer-events: none;/);
  assert.match(styles, /html\[data-player-sheet-moving\] \.player-transition-artwork \{ visibility: visible; \}/);
  assert.match(styles, /html\[data-player-sheet-moving\] \.player-expanded-artwork \.now-playing-art \{ visibility: hidden; \}/);
  assert.doesNotMatch(styles, /\.player-sheet-content \.player-expanded-artwork\s*\{[^}]*transform:/);
});

test("collapsed dock has no extra grab row and retains keyboard expansion", () => {
  const player = readFileSync(new URL("../src/components/app/player.tsx", import.meta.url), "utf8");
  assert.doesNotMatch(player, /player-grab-handle|player-sheet-grip|row-start-2/);
  assert.match(player, /aria-label="Expand player"\s+onKeyDown=\{[\s\S]*?event\.key === "ArrowUp"/);
});

test("slow drags follow their full distance and can reverse direction", () => {
  assert.equal(playerSheetProgress(0, 900, 540, 720), 0.5);
  assert.equal(playerSheetProgress(0, 900, 450, 720), 0.625);
  assert.equal(playerSheetProgress(0.625, 450, 630, 720), 0.375);
  assert.equal(playerSheetDestination(0.375, 0), 0);
});

test("short deliberate flicks use recent velocity, but a pause removes fling velocity", () => {
  const flick = [
    { y: 800, time: 0 },
    { y: 760, time: 40 },
    { y: 730, time: 70 },
  ];
  const velocity = playerSheetReleaseVelocity(flick, 720, 75);
  assert.ok(velocity > 0.72);
  assert.equal(playerSheetDestination(0.12, velocity), 1);
  assert.equal(playerSheetReleaseVelocity(flick, 720, 240), 0);
  assert.equal(playerSheetDestination(0.12, 0), 0);
});

test("slow gestures settle by distance rather than their small release velocity", () => {
  const slow = [
    { y: 900, time: 0 },
    { y: 700, time: 900 },
    { y: 570, time: 1600 },
  ];
  const velocity = playerSheetReleaseVelocity(slow, 720, 1620);
  assert.ok(velocity < 0.72);
  assert.equal(playerSheetDestination(0.54, velocity), 1);
  assert.equal(playerSheetDestination(0.46, velocity), 0);
});

test("endpoint resistance stays bounded and spring steps settle without a jump", () => {
  assert.ok(resistPlayerSheetProgress(-1) > -0.21);
  assert.ok(resistPlayerSheetProgress(2) < 1.21);

  let state = { position: 0.43, velocity: 0 };
  for (let frame = 0; frame < 180; frame++) state = stepPlayerSheetSpring(state, 1, 16);
  assert.ok(Math.abs(state.position - 1) < 0.001);
  assert.ok(Math.abs(state.velocity) < 0.01);
});
