import React from "react";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { Share } from "react-native";
import { WrappedBanner } from "../src/features/discover/Wrapped";
import { LiveContext } from "../src/navigation/live";
import { SheetHost } from "../src/ui/sheets";
import type { ScreenProps } from "../src/types";

jest.mock("../src/ui/icons", () => new Proxy({}, { get: () => "Icon" }));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));

const mockSongs: { volume: number; play: jest.Mock; pause: jest.Mock; release: jest.Mock }[] = [];
jest.mock("expo-audio", () => ({ createAudioPlayer: () => {
  const song = { volume: 1, play: jest.fn(), pause: jest.fn(), release: jest.fn(), seekTo: jest.fn(async () => {}),
    addListener: (_: string, tell: (status: object) => void) => { setTimeout(() => tell({ isLoaded: true, duration: 200 })); return { remove() {} }; } };
  mockSongs.push(song);
  return song;
} }));

const id = "00000000-0000-4000-8000-000000000001";
const wrapped = (deliveredAt: string) => ({ wrapped: { year: 2026, deliveredAt, playlistId: id, data: {
  year: 2026, window: { from: "2026-01-01", through: "2026-11-15" }, minutes: 1200, plays: 300, tracks: 90, artists: 40,
  topSongs: [{ trackId: id, title: "Song", artist: "Artist", album: null, plays: 20, minutes: 70 }],
  topArtists: [{ name: "Artist", plays: 50, minutes: 200, trackId: id }], topAlbums: [], hours: Array(24).fill(0),
  busiestDay: null, topMonth: null, activeDays: 1, streak: 1, newArtists: 0, hadHistoryBefore: false, firstPlay: null, listenerRank: null } } });

const toggle = jest.fn(), configure = jest.fn();

async function show(deliveredAt: string, always = false) {
  const go = jest.fn();
  const client = { request: async () => wrapped(deliveredAt), url: (path: string) => path, audio: async () => ({ uri: "song" }) };
  const player = { playing: true, toggle, configure, volume: 60 };
  render(<LiveContext.Provider value={{ player } as never}><SheetHost><WrappedBanner screen={{ client, go, player } as unknown as ScreenProps} always={always} /></SheetHost></LiveContext.Provider>);
  await act(async () => {});
  return go;
}

it("plays Wrapped from its banner to the shared summary and the playlist", async () => {
  const share = jest.spyOn(Share, "share").mockResolvedValue({ action: "sharedAction" });
  const go = await show(new Date().toISOString());
  await act(async () => { fireEvent.press(ui.getByLabelText("Your 2026 Wrapped is ready")); });
  ui.getByText("Your 2026 Wrapped");
  expect(ui.queryByText("Playlist")).toBeNull();
  // Its song plays instead of the listener's own music, until it is muted or closed.
  await act(async () => { await new Promise(done => setTimeout(done, 20)); });
  expect(toggle).toHaveBeenCalledTimes(1);
  expect(mockSongs).toHaveLength(1);
  expect(mockSongs[0]!.play).toHaveBeenCalled();
  fireEvent(ui.getByLabelText("Volume"), "valueChange", 30);
  expect(configure).toHaveBeenCalledWith({ volume: 30 });
  fireEvent.press(ui.getByLabelText("Mute sound"));
  expect(mockSongs[0]!.pause).toHaveBeenCalled();
  for (let i = 0; i < 12; i++) fireEvent.press(ui.getByLabelText("Next slide"));
  ui.getByText("My 2026 on Mint");
  fireEvent.press(ui.getByText("Share"));
  expect(share).toHaveBeenCalledWith({ message: expect.stringContaining("1,200 minutes") });
  fireEvent.press(ui.getByText("Playlist"));
  expect(go).toHaveBeenCalledWith({ kind: "playlist", id, title: "Your Top Songs 2026" });
  expect(ui.queryByLabelText("Close Wrapped")).toBeNull();
  expect(toggle).toHaveBeenCalledTimes(2);
  await new Promise(done => setTimeout(done, 900));
  expect(mockSongs.every(song => song.release.mock.calls.length === 1)).toBe(true);
});

it("leaves Home after two months but stays in Your listening", async () => {
  await show("2025-12-02T00:00:00Z");
  expect(ui.queryByLabelText(/Wrapped is ready/)).toBeNull();
  ui.unmount();
  await show("2025-12-02T00:00:00Z", true);
  ui.getByLabelText("Your 2026 Wrapped is ready");
});
