import React from "react";
import { act, render } from "@testing-library/react-native";
import { useSlideSong } from "../src/features/discover/useSlideSong";
import type { Client } from "../src/types";
import type { NativePlayer } from "../src/features/player/engine";

const mockPlayers: ReturnType<typeof mockPlayer>[] = [];
/** Like the phone's player, it fails when anything touches it after its release. */
function mockPlayer() {
  let released = false, volume = 1, report: ((status: object) => void) | undefined;
  const alive = () => { if (released) throw new Error("Cannot use shared object that was already released"); };
  return {
    playing: false, get released() { return released; }, get volume() { alive(); return volume; }, set volume(value) { alive(); volume = value; },
    addListener(_: string, listener: typeof report) { report = listener; return { remove() { report = undefined; } }; },
    loaded() { report?.({ isLoaded: true, duration: 200 }); },
    async seekTo() { alive(); }, play() { alive(); this.playing = true; }, pause() { alive(); this.playing = false; }, release() { alive(); released = true; },
  };
}
jest.mock("expo-audio", () => ({ createAudioPlayer: () => { const player = mockPlayer(); mockPlayers.push(player); return player; } }));

const screen = { client: { audio: async () => ({ uri: "song" }) } as unknown as Client, player: undefined as unknown as NativePlayer };
function Slide({ id }: { id?: string }) { useSlideSong(screen, id, false, 40); return null; }
beforeEach(() => { jest.useFakeTimers(); mockPlayers.length = 0; });
afterEach(() => jest.useRealTimers());

test("each slide's song fades in, and leaving one before it has loaded is harmless", async () => {
  const view = render(<Slide id="a" />);
  await act(async () => {});
  view.rerender(<Slide id="b" />);
  mockPlayers[0].loaded();
  await act(async () => { jest.advanceTimersByTime(1500); });
  expect(mockPlayers[0].released).toBe(true);
  mockPlayers[1].loaded();
  await act(async () => { jest.advanceTimersByTime(1500); });
  expect(mockPlayers[1]).toMatchObject({ playing: true, volume: 0.4 });
  view.unmount();
  await act(async () => { jest.advanceTimersByTime(1500); });
  expect(mockPlayers[1].released).toBe(true);
});
