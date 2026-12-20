import React from "react";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { Pressable } from "react-native";
import type { ScreenProps } from "../src/types";
import { HttpError } from "../src/services/transport";
import { SheetHost, useSheet } from "../src/ui/sheets";
import { AlbumVersionsSheet, SongVersionsSheet } from "../src/ui/versions";

jest.mock("expo-image", () => ({ Image: "Picture" }));
jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Icon" }));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));

type Asked = [path: string, method?: string, body?: unknown];
function page(answer: (...asked: Asked) => unknown) {
  const asked: Asked[] = [], notify = jest.fn();
  const client = { server: "https://mint.example", url: (path?: string) => path ?? "", read: () => undefined, write() {},
    request: async (...call: Asked) => { asked.push(call); return answer(...call); } };
  return { asked, notify, screen: { client, offline: false, notify, go: jest.fn() } as unknown as ScreenProps };
}
const settle = (ms = 0) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
const version = (given: object) => ({ source: "p1", name: "Shop", level: "lossless", format: "FLAC 16-bit", proven: 212, wait: 120, state: "available", canUse: true, best: false, note: null, ...given });
const track = "10000000-0000-4000-8000-000000000002";

it("shows each plugin's version, asks again while plugins answer, and uses one", async () => {
  let rounds = 0, picked = false;
  const { screen, asked } = page((path, method) => {
    if (method === "POST") { picked = true; return { pick: { source: "p1", state: "waiting" } }; }
    rounds++;
    return { own: false, playing: { source: "p0", name: "Tube", level: "standard", format: "Opus 160 kbit/s" }, askingDone: rounds > 1,
      pick: picked ? { source: "p1", state: "working" } : null,
      versions: [version({ best: true, state: picked ? "getting" : "available" }), version({ source: "p3", name: "Liar", state: "distrusted", canUse: false }),
        ...rounds > 1 ? [] : [version({ source: "p4", name: "CloudBox", state: "asking" })]] };
  });
  const close = jest.fn();
  render(<SongVersionsSheet screen={screen} song={track} album={{ kind: "library", id: "al_1" }} close={close} />);
  await settle();
  ui.getByText("Versions");
  ui.getByText("Each plugin that has this song, and what its copies have proven to be.");
  ui.getByText("Playing");
  expect(ui.getAllByText("LOSSLESS").length).toBe(1);
  ui.getByText("STANDARD");
  ui.getByText("FLAC 16-bit · proven on 212 songs · about 2 min");
  ui.getByText("Says lossless, but its files weren’t. Mint won’t pick it.");
  ui.getByText("Asking CloudBox…");
  ui.getByText("When nobody picks, Mint plays the best proven copy.");
  expect(ui.queryByLabelText("Use Liar’s version")).toBeNull();
  await settle(2100);
  expect(ui.queryByText("Asking CloudBox…")).toBeNull();
  expect(asked.filter(([, method]) => !method).length).toBe(2);
  fireEvent.press(ui.getByLabelText("Use Shop’s version"));
  await settle();
  expect(asked).toContainEqual([`/api/sources/songs/${track}/versions`, "POST", { source: "p1" }]);
  ui.getByText("Getting it… about 2 min");
  ui.getByText("Tube");
  expect(close).not.toHaveBeenCalled();
});

it("uses the best plugin for the whole album, and says why a pick was refused", async () => {
  const { screen, asked, notify } = page((path, method) => {
    if (method === "POST" && path.includes("/albums/")) return { asked: 9, already: 1, none: 2 };
    if (method === "POST") throw new HttpError(429, "Mint returned 429.");
    return { own: false, playing: null, askingDone: true, pick: null, versions: [version({ state: "playing", source: "p0", name: "Tube", level: "standard" }), version({ best: true })] };
  });
  const close = jest.fn();
  render(<SongVersionsSheet screen={screen} song={async () => track} album={{ kind: "library", id: "al_1" }} close={close} />);
  await settle();
  fireEvent.press(ui.getByLabelText("Use Shop’s version"));
  await settle();
  expect(notify).toHaveBeenCalledWith("You’ve picked as many versions as you can today. Try again tomorrow.");
  fireEvent.press(ui.getByLabelText("Use Shop for the whole album"));
  await settle();
  expect(asked).toContainEqual(["/api/sources/albums/versions", "POST", { kind: "library", id: "al_1", source: "p1" }]);
  expect(notify).toHaveBeenCalledWith("Getting 9 songs from Shop. The copies that play now stay until then.");
  expect(close).toHaveBeenCalled();
});

it("the server's own file has no choices", async () => {
  render(<SongVersionsSheet screen={page(() => ({ own: true, versions: [version({})], askingDone: true })).screen} song={track} close={() => {}} />);
  await settle();
  ui.getByText("Your server’s own file");
  expect(ui.queryByText("Use")).toBeNull();
});

it("an album's versions say how many songs each plugin has, and asks again while plugins answer", async () => {
  let rounds = 0;
  const { screen, asked } = page(() => ({ songs: 12, askingDone: ++rounds > 1, versions: [
    { source: "p1", name: "Shop", level: "lossless", has: 10, of: 12, best: true, canUse: true }, { source: "p2", name: "Tube", level: "standard", has: 12, of: 12, plays: 12, best: false, canUse: false },
    { source: "p3", name: "Fake", level: "unknown", has: 12, of: 12, distrusted: true, best: false, canUse: false }] }));
  render(<AlbumVersionsSheet screen={screen} album={{ kind: "catalog", id: "MPREb_x" }} close={() => {}} />);
  await settle();
  expect(asked[0]?.[0]).toBe("/api/sources/albums/versions?kind=catalog&id=MPREb_x");
  ui.getByText("Asking the plugins…");
  await settle(2100);
  expect(asked.length).toBe(2);
  expect(ui.queryByText("Asking the plugins…")).toBeNull();
  ui.getByText("Has 10 of 12 songs");
  ui.getByText("Has all 12 songs");
  ui.getByText("Playing");
  ui.getByText("Says more than its files were. Mint won’t pick it.");
  ui.getByLabelText("Use Shop for the whole album");
  expect(ui.queryByLabelText("Use Tube for the whole album")).toBeNull();
});

it("music playing under the sheet doesn't begin the asking again, nor throw slow answers away", async () => {
  let finish: (body: unknown) => void = () => {}, saved = 0;
  const { screen, asked, notify } = page(() => new Promise(resolve => { finish = resolve; }));
  const song = async () => { saved++; return track; }, first = jest.fn(), latest = jest.fn();
  const drawn = (close: () => void) => <SongVersionsSheet screen={{ ...screen, notify: text => notify(text) }} song={song} close={close} />;
  const { rerender } = render(drawn(first));
  await settle();
  // The sheet's host draws it again with every step of the playhead.
  for (let tick = 0; tick < 5; tick++) { rerender(drawn(() => latest())); await settle(); }
  expect(saved).toBe(1);
  expect(asked.length).toBe(1);
  await act(async () => finish({ own: false, askingDone: true, versions: [version({ best: true })] }));
  ui.getByLabelText("Use Shop’s version");
  for (let tick = 0; tick < 3; tick++) { rerender(drawn(() => latest())); await settle(); }
  expect(asked.length).toBe(1);
  expect(first).not.toHaveBeenCalled();
});

it("an album's sheet doesn't begin again either, and closes with the latest close when it can't be shown", async () => {
  let fail: (error: Error) => void = () => {};
  const { screen, asked, notify } = page(() => new Promise((_, reject) => { fail = reject; }));
  const first = jest.fn(), latest = jest.fn(), drawn = (close: () => void) => <AlbumVersionsSheet screen={{ ...screen }} album={{ kind: "catalog", id: "MPREb_x" }} close={close} />;
  const { rerender } = render(drawn(first));
  for (let tick = 0; tick < 5; tick++) { rerender(drawn(latest)); await settle(); }
  expect(asked.length).toBe(1);
  await act(async () => fail(new Error("Sources are unavailable.")));
  expect(notify).toHaveBeenCalledWith("Sources are unavailable.");
  expect(latest).toHaveBeenCalledTimes(1);
  expect(first).not.toHaveBeenCalled();
});

it("the host hands a sheet the same close at every redraw", async () => {
  const seen = new Set<() => void>();
  const Open = () => { const open = useSheet(); return <Pressable accessibilityLabel="Open" onPress={() => open(close => { seen.add(close); return null; })} />; };
  const { rerender } = render(<SheetHost><Open /></SheetHost>);
  fireEvent.press(ui.getByLabelText("Open"));
  for (let tick = 0; tick < 3; tick++) rerender(<SheetHost><Open /></SheetHost>);
  expect(seen.size).toBe(1);
});

it("a song that is still being saved says so", async () => {
  render(<SongVersionsSheet screen={page(() => ({ own: false, saving: true, playing: null, versions: [], askingDone: false })).screen} song={track} close={() => {}} />);
  await settle();
  ui.getByText(/still being saved/);
  expect(ui.queryByText("Playing")).toBeNull();
});
