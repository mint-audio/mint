import React from "react";
import { AccessibilityInfo, Text } from "react-native";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { Songs } from "../src/screens/CollectionScreen";
import { Actions } from "../src/ui/trackActions";
import { SheetHost } from "../src/ui/sheets";
import { useReduceMotion } from "../src/hooks/useReduceMotion";
import type { RemoveSong, ScreenProps, Track } from "../src/types";

jest.mock("../src/ui/icons", () => new Proxy({}, { get: () => "Icon" }));
jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Icon" }));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock("@react-navigation/native", () => ({ useFocusEffect: (run: () => void) => require("react").useEffect(run, [run]) }));
jest.mock("../src/ui/reorder", () => ({ Swipe: ({ children }: { children: React.ReactNode }) => children, ReorderList: () => null, DragHandle: () => null }));
jest.mock("../src/ui/headers", () => ({ CollectionHeader: () => null }));
jest.mock("../src/ui/pageHeader", () => ({ usePageScroll: () => ({}) }));
jest.mock("../src/ui/primitives", () => { const { Text } = require("react-native"); return { Art: () => null, ArtistLine: Text, ArtistNames: ({ track }: { track: { artist: string } }) => <Text>{track.artist}</Text>, Button: ({ label, onPress }: { label: string; onPress(): void }) => <Text onPress={onPress}>{label}</Text>, SearchPill: () => null, Chip: () => null, Field: () => null }; });
jest.mock("../src/ui/wash", () => ({ useWash: () => {} }));
jest.mock("../src/ui/share", () => ({}));
jest.mock("../src/features/library/DownloadButton", () => ({ DownloadButton: () => null }));
jest.mock("../src/features/library/controls", () => ({}));
jest.mock("../src/features/player/SoundSheet", () => ({}));
jest.mock("../src/features/catalog/radio", () => ({ useRadio: () => jest.fn() }));
jest.mock("../src/features/catalog/imports", () => ({ useImportStore: () => null }));

const song = (id: string) => ({ id, title: `Song ${id}`, artist: "Artist", album: null, durationSec: 90, artworkUrl: "", stage: "ready" });

it("groups the history by day, folds repeats and removes them all from the song's menu", async () => {
  const today = new Date(), yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1, 12);
  let entries = [["1", "a", today], ["2", "a", today], ["3", "b", yesterday]]
    .map(([id, track, at]) => ({ event: { id, createdAt: (at as Date).toISOString(), listenedMs: 9000 }, track: song(track as string) }));
  const removed: string[] = [], play = jest.fn();
  const client = { url: () => "", read: () => undefined, write: () => {}, request: async (path: string, method = "GET") => {
    if (method === "DELETE") { const id = path.split("/").at(-1)!; removed.push(id); entries = entries.filter(entry => entry.event.id !== id); return {}; }
    return path.startsWith("/api/music/history") ? { entries } : { privateSession: false };
  } };
  let menu!: { track: Track; from?: RemoveSong };
  const screen = { client, route: { kind: "history" }, player: { play }, liked: new Set(), downloads: [], notify: jest.fn(), lists: { refresh() {} },
    actions: (track: Track, _add: undefined, from?: RemoveSong) => { menu = { track, from }; } } as unknown as ScreenProps;
  render(<SheetHost><Songs {...screen} /></SheetHost>);
  await act(async () => {});
  ui.getByText("Today");
  ui.getByText("Yesterday");
  expect(ui.getAllByText(/Song a/)).toHaveLength(1);
  ui.getByText(/ · 2 times · Artist$/);
  fireEvent.press(ui.getByText("Song b"));
  await act(async () => {});
  expect(play.mock.calls[0][0].map((track: Track) => track.id)).toEqual(["a", "b"]);
  expect(play.mock.calls[0][1]).toBe(1);
  fireEvent.press(ui.getByLabelText("More options for Song a"));
  const list = menu;
  ui.unmount();
  render(<Actions screen={screen} track={list.track} from={list.from} remove={async () => {}} close={() => {}} />);
  await act(async () => { fireEvent.press(ui.getByLabelText("Remove 2 plays from history")); });
  expect(removed).toEqual(["1", "2"]);
});

it("follows the phone's Reduce Motion setting as it changes", async () => {
  const listen = jest.spyOn(AccessibilityInfo, "addEventListener");
  const Shown = () => <Text>{useReduceMotion() ? "still" : "moving"}</Text>;
  render(<Shown />);
  await act(async () => {});
  const change = listen.mock.calls.find(([name]) => (name as string) === "reduceMotionChanged")?.[1] as unknown as (on: boolean) => void;
  act(() => change(true));
  ui.getByText("still");
  act(() => change(false));
  ui.getByText("moving");
});
