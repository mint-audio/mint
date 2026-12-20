import React from "react";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { CHOOSING } from "@mint/client/choosing";
import { Sources } from "../src/screens/SourcesScreen";
import type { ScreenProps } from "../src/types";
import { Art } from "../src/ui/primitives";
import { SongDetails } from "../src/ui/origin";

jest.mock("expo-image", () => ({ Image: "Picture" }));
jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Icon" }));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));

const stats = { songs: 3, asked: 9, had: 9, silent: 0, tried: 9, saved: 9, bytes: 1, startMs: 400, speed: 1, bitrate: 900, lossless: 1, overstated: 0 };
const server = { mode: null as string | null, order: null as string[] | null, mayChoose: true, server: { mode: "fastest", highest: "cd" },
  sources: [{ id: "program:demo", name: "Demo", here: true, volunteers: 0, stats }, { id: "other", name: "Other", here: true, volunteers: 0, stats: null }] };
type Asked = [path: string, method?: string, body?: unknown];
function page(answer: (...asked: Asked) => unknown, offline = false) {
  const asked: Asked[] = [], notify = jest.fn();
  const client = { server: "https://mint.example", url: (path?: string) => path ?? "", read: () => undefined, write() {},
    request: async (...call: Asked) => { asked.push(call); return answer(...call); } };
  return { asked, notify, screen: { client, offline, notify, go: jest.fn() } as unknown as ScreenProps };
}
const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

it("offers every way to choose, saves one at once and goes back if that fails", async () => {
  let works = true;
  const { screen, asked, notify } = page((_path, method, body) => {
    if (method !== "PUT") return server;
    if (!works) throw new Error("No room.");
    return { ...server, ...body as object };
  });
  render(<Sources {...screen} />);
  await settle();
  for (const { title } of CHOOSING) expect(ui.getAllByText(title).length).toBeGreaterThan(0);
  ui.getByText("Fastest for now");
  ui.getByText("Lossless · Answers in 0.4 s · 3 songs");
  expect(ui.queryByLabelText("Move Demo")).toBeNull();
  const option = (title: string) => ui.getByRole("radio", { name: new RegExp(`^${title}\\.`) });
  fireEvent.press(option("My order"));
  expect(option("My order").props.accessibilityState.checked).toBe(true);
  await settle();
  fireEvent(ui.getByLabelText("Move Demo"), "accessibilityAction", { nativeEvent: { actionName: "increment" } });
  await settle();
  expect(asked.slice(1)).toEqual([["/api/sources", "PUT", { mode: "order" }], ["/api/sources", "PUT", { order: ["other", "program:demo"] }]]);
  works = false;
  fireEvent.press(option("Best quality"));
  await settle();
  expect(notify).toHaveBeenCalledWith("No room.");
  expect(option("Best quality").props.accessibilityState.checked).toBe(false);
});

it("only tells where members can't choose, or where there is one source", async () => {
  render(<Sources {...page(() => ({ ...server, mayChoose: false })).screen} />);
  await settle();
  expect(ui.queryByRole("radio")).toBeNull();
  ui.getByText(/Whoever runs this server decides/);
  render(<Sources {...page(() => ({ ...server, sources: server.sources.slice(0, 1) })).screen} />);
  await settle();
  ui.getByText(/nothing to choose/);
});

it("a song's details say why its file was taken", async () => {
  const track = { id: "20000000-0000-4000-8000-000000000001", title: "Paper Boats", artist: "Komi" };
  const { screen } = page(path => path.startsWith("/api/sources/songs/") ? { mode: "best", reason: "Demo had the best quality (lossless).", chosenAt: "2026-12-17T10:00:00Z", quality: { codec: "flac", lossless: true },
    offers: [{ source: "a", name: "Demo", volunteer: true, answer: "yes", taken: true }, { source: "b", name: "Other", answer: "silent" }] } : {});
  render(<SongDetails screen={screen} track={track} close={() => {}} />);
  await settle();
  for (const text of ["Why this one?", "FLAC", "Demo had the best quality (lossless).", "Didn’t answer in time", "a volunteer’s computer"]) ui.getByText(text, { exact: false });
  const none = page(() => { throw new Error("Not found"); });
  ui.unmount();
  render(<SongDetails screen={none.screen} track={track} close={() => {}} />);
  await settle();
  expect(ui.queryByText("Why this one?")).toBeNull();
});

it("a plugin's cover that didn't come is asked for again, and others aren't", () => {
  jest.useFakeTimers();
  const cover = (uri: string) => { render(<Art uri={uri} size={50} />); return () => ui.UNSAFE_queryByType("Picture" as never); };
  let picture = cover("https://mint.example/api/plugins/00000000-0000-4000-8000-000000000002/picture?u=a");
  act(() => picture()!.props.onError());
  expect(picture()).toBeNull();
  act(() => { jest.advanceTimersByTime(2000); });
  expect(picture()).toBeTruthy();
  ui.unmount();
  picture = cover("https://mint.example/api/artwork/1");
  act(() => picture()!.props.onError());
  act(() => { jest.advanceTimersByTime(60_000); });
  expect(picture()).toBeNull();
  jest.useRealTimers();
});
