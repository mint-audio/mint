import React from "react";
import { Linking } from "react-native";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { currentSources, setSources } from "@mint/client/plugins";
import * as Imports from "../src/features/catalog/imports";
import { Starters } from "../src/features/discover/Starters";
import { playlistTiles, providerSong } from "../src/features/discover/data";
import { tileRoute, tileTracks } from "../src/features/discover/tiles";
import { learnSources, recallSources } from "../src/features/sources";
import { Artist } from "../src/screens/ArtistScreen";
import { SongSearch } from "../src/screens/CollectionScreen";
import { Results } from "../src/screens/SearchScreen";
import type { Client, ScreenProps } from "../src/types";
import { OriginLine, PluginHint, SongDetails } from "../src/ui/origin";

jest.mock("expo-audio", () => ({}));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));

const hash = "abcdefghij_-12345678", list = `MPREplugin_${hash}`, artist = `UCplugin_${hash}`;
const origin = { from: "Free music", link: "https://music.example/1", license: { name: "CC BY 4.0", url: "https://creativecommons.org/licenses/by/4.0/" }, credit: null };
const song = { kind: "song", provider_id: "9qnqYL0eNNI", title: "Paper Boats", artist: "Komi", duration_seconds: 61, artist_ids: [artist], importable: true, origin };
const free = { id: "00000000-0000-4000-8000-000000000002", name: "Free music", search: ["song", "playlist"], shelves: true };
const none = { catalog: null, downloads: null, videos: false, imports: false, plugins: [] }, one = { ...none, imports: true, plugins: [free] };
const admin = { role: "admin" };

function fake(answer: (path: string) => unknown = () => { throw new Error("offline"); }) {
  const records: Record<string, unknown> = {}, asked: string[] = [], go = jest.fn();
  const client = { server: "https://mint.example", url: (path?: string) => path ?? "", read: (key: string) => records[key], write: (key: string, value: unknown) => { records[key] = value; },
    request: async (path: string) => { asked.push(path); return answer(path); } } as unknown as Client;
  return { client, asked, go, screen: { client, go, notify: jest.fn(), liked: new Set(), downloads: [], route: { kind: "search" }, player: {} } as unknown as ScreenProps };
}
const library = (path: string) => path.startsWith("/api/player/catalog") ? { items: [], total: 0, start: 0 } : path.startsWith("/api/plugins/") ? null : { collections: [], songs: [] };
async function search(screen: ScreenProps, filter: "All" | "Playlists" = "All") {
  jest.useFakeTimers();
  render(<Results screen={screen} query="paper" filter={filter} recent={[]} pick={() => {}} opened={() => {}} />);
  for (let i = 0; i < 6; i++) await act(async () => { await jest.advanceTimersByTimeAsync(200); });
  jest.useRealTimers();
}
afterEach(() => act(() => setSources(null)));

it("remembers what the server can do, for the next start and for offline", () => {
  const { client } = fake();
  learnSources(client, { sources: one, user: admin });
  setSources(null);
  expect(currentSources().catalog).toBe("the catalog");
  recallSources(client);
  expect([currentSources().catalog, currentSources().plugins[0].name]).toEqual([null, "Free music"]);
  // Another server's listener starts from what that server said.
  recallSources(fake().client);
  expect(currentSources().catalog).toBe("the catalog");
});

it("shows what plugins found among the normal results, and who gave no answer", async () => {
  setSources({ sources: one });
  const { screen, asked } = fake(path => library(path) ?? { results: [song, { ...song, kind: "playlist", provider_id: list, title: "Open air", importable: false }], failed: ["Tiny Orchestra"] });
  await search(screen);
  ui.getByLabelText("Paper Boats, Komi");
  ui.getByText("Open air");
  ui.getByText("Tiny Orchestra didn’t answer.");
  expect(asked.filter(path => path.includes("/catalog/search"))).toEqual([]);
});

it("still shows what plugins found on a server from before this version", async () => {
  const { screen } = fake(path => path.startsWith("/api/plugins/search") ? { shelves: [{ id: "p", title: "Open songs", subtitle: "From Example", kind: "songs",
    items: [{ title: "Paper Boats", artist: "Komi", videoId: "9qnqYL0eNNI", importable: true, context: { query: "paper" } }] }] } : library(path) ?? { results: [] });
  await search(screen);
  ui.getByText("Open songs");
  ui.getByLabelText("Paper Boats, Komi");
  expect(ui.queryByText("No matches")).toBeNull();
});

it("pages through plugins' playlists, which open like albums", async () => {
  setSources({ sources: one });
  const { screen, go } = fake(path => library(path) ?? (path.includes("kind=playlist") ? { results: [{ ...song, kind: "playlist", provider_id: list, title: "Open air" }] } : { results: [] }));
  await search(screen, "Playlists");
  fireEvent.press(ui.getByText("Open air"));
  expect(go).toHaveBeenCalledWith({ kind: "album", id: list, title: "Open air" });
});

it("searches only the library without plugins", async () => {
  setSources({ sources: none });
  const { screen, asked } = fake(library);
  await search(screen);
  ui.getByText("No matches");
  expect(asked.filter(path => !path.startsWith("/api/player/catalog?kind=library") && path !== "/api/music/collections" && !path.startsWith("/api/people/find"))).toEqual([]);
});

it("keeps a plugin song's origin, and never plays its playlist as one of the library", async () => {
  expect(providerSong(song, { query: "paper" })).toMatchObject({ videoId: "9qnqYL0eNNI", artistId: artist, origin, context: { query: "paper" } });
  const [tile] = playlistTiles([song, { ...song, kind: "playlist", provider_id: list, title: "Open air" }]);
  expect(tile).toMatchObject({ id: list, subtitle: "Free music" });
  expect(tileRoute(tile).kind).toBe("album");
  expect(await tileTracks(fake().client, tile)).toBeNull();
});

it("a plugin's artist can't be followed, and says who they are", async () => {
  setSources({ sources: one });
  const { screen, asked } = fake(() => ({ name: "Komi", items: [{ ...song, video_id: song.provider_id }], description: "Plays the piano.", origin }));
  render(<Artist screen={{ ...screen, route: { kind: "artist", id: artist } }} />);
  await act(async () => {});
  ui.getByText("Plays the piano.");
  ui.getByText("Radio");
  expect(ui.queryByText("Follow")).toBeNull();
  expect(asked.filter(path => path.includes("follows") || path.includes("artist-link"))).toEqual([]);
});

it("finds plugins' songs for a playlist", async () => {
  setSources({ sources: one });
  const { client } = fake(path => path.startsWith("/api/plugins/") ? { results: [song] } : { items: [], total: 0, start: 0 });
  const store = { ensureTrack: jest.fn(async () => "00000000-0000-4000-8000-000000000003") }, add = jest.fn(async () => {});
  jest.spyOn(Imports, "useImportStore").mockReturnValue(store as never);
  render(<SongSearch client={client} offline={false} add={add} initial="paper" />);
  await act(async () => {});
  await act(async () => { fireEvent.press(ui.getByLabelText("Add Paper Boats by Komi")); });
  expect(add).toHaveBeenCalledWith("00000000-0000-4000-8000-000000000003");
  jest.restoreAllMocks();
});

it("details link the source and licence, and ask about songs already in Mint", async () => {
  const open = jest.spyOn(Linking, "openURL").mockResolvedValue(true);
  const { screen, asked } = fake(() => ({ track: { origin } }));
  render(<SongDetails screen={screen} track={{ id: "00000000-0000-4000-8000-000000000003", title: "Paper Boats", artist: "Komi" }} close={() => {}} />);
  await act(async () => {});
  expect(asked).toEqual(["/api/player/info/00000000-0000-4000-8000-000000000003", "/api/sources/songs/00000000-0000-4000-8000-000000000003"]);
  fireEvent.press(ui.getByLabelText("CC BY 4.0"));
  expect(open).toHaveBeenCalledWith("https://creativecommons.org/licenses/by/4.0/");
  ui.unmount();
  render(<OriginLine origin={{ from: "Free music", link: "javascript:alert(1)" }} />);
  fireEvent.press(ui.getByText("Free music"));
  expect(open).toHaveBeenCalledTimes(1);
});

it("an empty Mint without plugins offers no search, and only admins hear of plugins", async () => {
  const { screen, client, asked } = fake();
  learnSources(client, { sources: none, user: admin });
  render(<Starters screen={screen} reload={() => {}} />);
  ui.getByText("No music here yet");
  ui.getByText("See plugins");
  expect(ui.queryByText("Search")).toBeNull();
  expect(asked).toEqual([]);
  ui.unmount();
  learnSources(client, { sources: none, user: { role: "user" } });
  render(<PluginHint client={client} />);
  expect(ui.toJSON()).toBeNull();
});
