import React from "react";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { MixCards, MixPage } from "../src/screens/MixScreen";
import { Artist } from "../src/screens/ArtistScreen";
import type { ScreenProps } from "../src/types";

const mockStore = { playSet: jest.fn(), seed: jest.fn(), play: jest.fn() };
jest.mock("../src/features/discover/useSlideSong", () => ({ useSlideSong() {} }));
jest.mock("../src/ui/icons", () => new Proxy({}, { get: () => "Icon" }));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock("../src/ui/rows", () => ({ SongRow: ({ song }: { song: { title: string } }) => { const { Text } = require("react-native"); return <Text>{song.title}</Text>; } }));
jest.mock("../src/features/catalog/imports", () => ({
  useImportStore: () => mockStore, useImports: () => ({ entries: {}, linked: new Set(), pendingPlay: null }),
  importSong: (song: object) => song,
}));

const song = (n: number, artist: string) => ({ title: `Song ${n}`, artist, album: null, artworkUrl: null, durationSec: null, artistIds: [],
  videoId: `video_id_0${n}`, importable: true, library: null, context: { artistId: "UC1" } });
const answers: Record<string, unknown> = {
  "/api/music/weekly": { songs: [song(1, "Alpha"), song(2, "Beta")] },
  "/api/music/recap": { period: "last", report: null, items: [{ item: { id: "a", title: "Top", artist: "Alpha" }, reason: "3 plays" }] },
  "/api/music/recap?period=year": { period: "year", report: null, items: [] },
  "/api/music/pace": { period: "walk", items: [{ item: { id: "w", title: "Stroll", artist: "Alpha" }, reason: "In step" }] },
  "/api/music/pace?period=run": { period: "run", items: [] },
  "/api/wrapped": { wrapped: null },
  "/api/music/discover?mode=last-year": { items: [{ item: { id: "y", title: "Old flame", artist: "Alpha" }, reason: "Played a year ago" }] },
  "/api/music/catalog/ytmusic/artist/UCalpha": { name: "Alpha", items: [] },
  "/api/music/recap/artist?name=Alpha": { plays: 1214, items: [{ item: { id: "a", title: "Top", artist: "Alpha" }, reason: "900 plays" }] },
  "/api/music/catalog/ytmusic/artist/UCgamma": { name: "Gamma", items: [] },
  "/api/music/recap/artist?name=Gamma": { plays: 9, items: [{ item: { id: "g", title: "Once", artist: "Gamma" }, reason: "9 plays" }] },
};

function screen(id: string) {
  const request = jest.fn(async (path: string) => { if (path in answers) return answers[path]; throw new Error("offline"); });
  return { client: { request, url: (path: string) => path, read: (key: string) => key === "get:/api/music/preferences" ? { excludedArtists: ["beta"] } : undefined }, route: { kind: "mix", id }, downloads: [],
    go: jest.fn(), notify: jest.fn(), player: { play: jest.fn() } } as unknown as ScreenProps & { player: { play: jest.Mock } };
}

it("plays library songs at once and hands new songs to the importer", async () => {
  const props = screen("");
  render(<MixCards screen={props} mixes={["weekly", "recap", "later"]} />);
  await act(async () => { fireEvent.press(ui.getByLabelText("Play Your listening")); });
  expect(props.player.play).toHaveBeenCalledWith([expect.objectContaining({ id: "a" })]);
  await act(async () => { fireEvent.press(ui.getByLabelText("Play New for you")); });
  const [songs, context] = mockStore.playSet.mock.calls[0];
  expect(songs).toHaveLength(2);
  expect(context(songs[1])).toEqual({ artistId: "UC1" });
  expect(props.player.play).toHaveBeenCalledTimes(1);
});

it("leaves blocked artists out of New for you", async () => {
  render(<MixPage screen={screen("weekly")} />);
  await act(async () => {});
  ui.getByText("Song 1");
  expect(ui.queryByText("Song 2")).toBeNull();
});

it("shows the month the server picked until another is chosen", async () => {
  render(<MixPage screen={screen("recap")} />);
  await act(async () => {});
  expect(ui.getByText("Top")).toBeTruthy();
  expect(ui.getByRole("button", { name: "Last month" }).props.accessibilityState.selected).toBe(true);
  await act(async () => { fireEvent.press(ui.getByText("This year")); });
  expect(ui.queryByText("Top")).toBeNull();
  ui.getByText(/top songs show up here/);
});

it("asks how fast before it plays a mix for the road", async () => {
  render(<MixCards screen={screen("")} mixes={["pace"]} />);
  expect(ui.getAllByText("On the move").length).toBeGreaterThan(0);
  expect(ui.queryByLabelText("Play On the move")).toBeNull();
  render(<MixPage screen={screen("pace")} />);
  await act(async () => {});
  ui.getByText("Stroll");
  await act(async () => { fireEvent.press(ui.getByText("Run")); });
  ui.getByText(/No songs at this pace/);
});

it("plays what was on a year ago", async () => {
  const props = screen("");
  render(<MixCards screen={props} mixes={["last-year"]} />);
  await act(async () => { fireEvent.press(ui.getByLabelText("Play This week last year")); });
  expect(props.player.play).toHaveBeenCalledWith([expect.objectContaining({ id: "y" })]);
});

it("says how often an artist was played and plays the top songs, once that means something", async () => {
  const props = screen("UCalpha");
  const view = render(<Artist screen={props} />);
  await act(async () => {});
  await act(async () => {});
  fireEvent.press(ui.getByText("You’ve played them 1,214 times"));
  expect(props.player.play).toHaveBeenCalledWith([expect.objectContaining({ id: "a" })]);
  view.unmount();
  render(<Artist screen={screen("UCgamma")} />);
  await act(async () => {});
  await act(async () => {});
  expect(ui.getAllByText("Gamma").length).toBeGreaterThan(0);
  expect(ui.queryByText(/played them/)).toBeNull();
});
