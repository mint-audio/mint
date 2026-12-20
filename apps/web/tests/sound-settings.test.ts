import assert from "node:assert/strict";
import test from "node:test";
import * as React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { SOUND } from "@mint/client/sound";
import { defaultDsp } from "@mint/client/playback";
import { PlaybackSettingsPanel } from "../src/components/app/playback-settings";
import type { PlayerState } from "../src/lib/player-protocol";

test("Settings shows every sound setting of the shared list, as the phone app does", () => {
  const state = { dsp: { ...defaultDsp, enabled: true, normalize: true, crossfade: 6 }, dspAvailable: true } as PlayerState;
  const html = renderToStaticMarkup(React.createElement(PlaybackSettingsPanel, { state, command: async () => true }));
  for (const { title } of Object.values(SOUND)) assert.ok(html.includes(`>${title}<`), `${title} is missing from the web settings`);
});
