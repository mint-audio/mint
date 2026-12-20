import React from "react";
import { fireEvent, fireEventAsync, render, screen, waitFor } from "@testing-library/react-native";
import { SafeAreaProvider } from "react-native-safe-area-context";
import { openBrowserAsync } from "expo-web-browser";
import * as Picker from "expo-document-picker";
import { Imports } from "../src/screens/ImportsScreen";
import { ImportProvider } from "../src/features/catalog/imports";
import { SheetHost } from "../src/ui/sheets";
import type { ScreenProps } from "../src/types";

jest.mock("@expo/vector-icons/Ionicons", () => "Ionicons");
jest.mock("expo-image", () => ({ Image: "Image" }));
jest.mock("expo-linear-gradient", () => ({ LinearGradient: "Gradient" }));
jest.mock("expo-crypto", () => ({ randomUUID: () => "fixture" }));
jest.mock("expo-video", () => ({ useVideoPlayer: jest.fn(), VideoView: "VideoView" }));
jest.mock("expo/fetch", () => ({ fetch: jest.fn() }));
jest.mock("expo-web-browser", () => ({ openBrowserAsync: jest.fn() }));
jest.mock("expo-document-picker", () => ({ getDocumentAsync: jest.fn() }));
jest.mock("expo-file-system", () => ({ Paths: { cache: { uri: "file:///cache/" } }, File: class {
  uri: string; exists = true; size = 10;
  constructor(uri: string) { this.uri = uri; }
  async bytes() { return new Uint8Array(Buffer.from(this.uri.includes("history")
    ? JSON.stringify([{ endTime: "2023-05-01 14:03", artistName: "A", trackName: "One", msPlayed: 200000 }]) : "Track Name,Artist Name\nOne,A")); }
  delete() {}
} }));
jest.mock("react-native-safe-area-context", () => require("react-native-safe-area-context/jest/mock").default);

const id = "10000000-0000-4000-8000-000000000001", item = "10000000-0000-4000-8000-000000000002";
const detail = { id, provider: "list", createdAt: "2026-01-01T00:00:00Z", status: "done", counts: { pending: 0, imported: 1, failed: 1 }, sources: [], lists: true,
  failed: [{ id: item, title: "Lost", artists: ["Singer"], reason: "Mint couldn’t find this song.", canRetry: true, canAttachSource: true }] };

function open(overview: object) {
  const request = jest.fn(async (path: string, method = "GET", body?: unknown): Promise<unknown> => {
    if (path === "/api/spotify-import") return overview;
    if (path.includes("/library?")) return { tracks: [{ id: "own", title: "Lost (Remaster)", artist: "Singer", stage: "ready", durationSec: 60, artworkUrl: "" }], nextPage: null };
    if (path.includes("/catalog/search")) return { results: [] };
    return path.endsWith("/source") ? { ok: !!body && method === "POST" } : detail;
  });
  const props = { client: { request, url: () => "", read: () => undefined, fetch: jest.fn() }, offline: false, notify: jest.fn(), liked: new Set(), downloads: [],
    route: { kind: "imports" }, player: { play: jest.fn(), queue: [], position: 0, duration: 0 } } as unknown as ScreenProps;
  render(<SafeAreaProvider><ImportProvider client={props.client} player={props.player} notify={props.notify}><SheetHost><Imports {...props} /></SheetHost></ImportProvider></SafeAreaProvider>);
  return { request, props };
}
const overview = { configured: false, lists: true, providers: { spotify: false, youtube: false }, imports: [] };

test("a pasted link starts an import without any sign-in", async () => {
  const { request } = open(overview);
  fireEvent.changeText(await screen.findByLabelText("Playlist link or songs"), " https://open.spotify.com/playlist/abc ");
  expect(screen.queryByText("Connect Spotify")).toBeNull();
  await fireEventAsync.press(screen.getByText("Bring it over"));
  expect(request).toHaveBeenCalledWith("/api/spotify-import/list", "POST", { link: "https://open.spotify.com/playlist/abc" });
  expect(await screen.findByText(/1 of 2 imported/)).toBeTruthy();
});

test("each service that a plugin brings can be signed in to", async () => {
  const services = [{ id: "videos", name: "Videos", links: true, example: null, account: false }, { id: "notes", name: "Notes", links: false, example: null, account: true }];
  const { request } = open({ ...overview, services });
  expect(await screen.findByText(/link to a public Videos playlist/)).toBeTruthy();
  expect(screen.queryByText("Connect Videos")).toBeNull();
  request.mockImplementation(async (path: string) => path.endsWith("/start") ? { url: "https://notes.example/authorize?state=1", importId: id } : path === "/api/spotify-import" ? overview : detail);
  await fireEventAsync.press(screen.getByText("Connect Notes"));
  expect(request).toHaveBeenCalledWith("/api/spotify-import/start", "POST", { service: "notes" });
  expect(openBrowserAsync).toHaveBeenCalledWith("https://notes.example/authorize?state=1");
});

test("without a plugin for links only songs and files are asked for", async () => {
  open({ ...overview, services: [] });
  expect(await screen.findByLabelText("Your songs")).toBeTruthy();
  expect(screen.queryByText(/Paste a link/)).toBeNull();
});

test("exported files become playlists named after them", async () => {
  jest.mocked(Picker.getDocumentAsync).mockResolvedValue({ canceled: false, assets: [{ name: "Road_trip.csv", uri: "file:///cache/a.csv", lastModified: 0 }] } as never);
  const { request } = open(overview);
  await fireEventAsync.press(await screen.findByText("Choose files"));
  await waitFor(() => expect(request).toHaveBeenCalledWith("/api/spotify-import/list", "POST",
    { playlists: [{ title: "Road trip", songs: [{ title: "One", artists: ["A"] }] }] }));
});

test("a listening history is sent as plays", async () => {
  jest.mocked(Picker.getDocumentAsync).mockResolvedValue({ canceled: false, assets: [{ name: "StreamingHistory_music_0.json", uri: "file:///cache/history.json", lastModified: 0 }] } as never);
  const { request } = open(overview);
  await fireEventAsync.press(await screen.findByText("Choose files"));
  await waitFor(() => expect(request).toHaveBeenCalledWith("/api/spotify-import/list", "POST",
    { playlists: [], history: [{ title: "One", artists: ["A"], plays: [[Date.UTC(2023, 4, 1, 14, 3) / 60_000, 200]] }] }));
});

test("a missed song is found by search, heard from its cover and put in its place", async () => {
  const { request, props } = open({ ...overview, imports: [detail] });
  fireEvent.press(await screen.findByText(/Finished/));
  fireEvent.press(await screen.findByText("Find it"));
  expect(screen.getByLabelText("Search for songs").props.value).toBe("Singer Lost");
  fireEvent.press(await screen.findByLabelText("Play Lost (Remaster) by Singer"));
  expect(props.player.play).toHaveBeenCalledWith([expect.objectContaining({ id: "own" })]);
  await fireEventAsync.press(screen.getByText("Lost (Remaster)"));
  await waitFor(() => expect(request).toHaveBeenCalledWith(`/api/spotify-import/items/${item}/source`, "POST", { trackId: "own" }));
  await waitFor(() => expect(screen.queryByLabelText("Search for songs")).toBeNull());
});

test("an older server offers nothing it can't do", async () => {
  open({ configured: false, imports: [] });
  expect(await screen.findByText("Imports aren’t available on this server.")).toBeTruthy();
  expect(screen.queryByText("Bring it over")).toBeNull();
});
