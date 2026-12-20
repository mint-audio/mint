import React from "react";
import { act, render, screen as ui } from "@testing-library/react-native";
import type { ScreenProps, Track } from "../src/types";
import { ArtistLine } from "../src/ui/primitives";
import { SongDetails } from "../src/ui/origin";

jest.mock("expo-image", () => ({ Image: "Picture" }));
jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Icon" }));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));

const cloudbox = { source: "program:cloudbox", name: "CloudBox", quality: { codec: "flac", lossless: true, bitDepth: 24, sampleRate: 96000, bitrate: null, bytes: null } };
const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

it("a song that another source has says so beside its artist, as on the web", () => {
  render(<ArtistLine explicit also={[cloudbox, { source: "free", name: "Free music", quality: null }]} style={{}}>Paper Lanterns</ArtistLine>);
  ui.getByText("Hi-res in CloudBox");
  ui.getByLabelText("Hi-res in CloudBox, Also in Free music");
  ui.getByLabelText("Explicit");
  ui.unmount();
  render(<ArtistLine also={[{ name: "No source" } as never]} style={{}}>Paper Lanterns</ArtistLine>);
  expect(ui.queryByText(/ in /)).toBeNull();
});

it("a saved song's details say where its file is from and who describes it", async () => {
  const asked: string[] = [];
  const client = { server: "https://mint.example", url: (path?: string) => path ?? "", read: () => undefined, write() {},
    request: async (path: string) => { asked.push(path); if (path.startsWith("/api/player/info/")) return { track: { origin: { from: "CloudBox" },
      described: { id: "abcdefghijk", albumId: "MPREb_x", artistIds: ["UCx"], name: "Music" }, also: [{ ...cloudbox, source: "free", name: "Free music" }] } }; throw new Error("Not found"); } };
  const screen = { client, offline: false, notify: jest.fn(), go: jest.fn() } as unknown as ScreenProps;
  const track: Track = { id: "20000000-0000-4000-8000-000000000001", title: "Night Bus", artist: "Paper Lanterns", origin: { from: "CloudBox", link: null, license: null, credit: null } };
  render(<SongDetails screen={screen} track={track} close={() => {}} />);
  await settle();
  expect(asked).toContain(`/api/player/info/${track.id}`);
  for (const text of ["CloudBox", "Music", "Described by", "Also in", "Free music · FLAC · 24-bit · 96 kHz"]) ui.getByText(text);
});
