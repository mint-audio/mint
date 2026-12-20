import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import React from "react";
import { Alert, Linking, Share } from "react-native";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { readPanel } from "@mint/client/feature-ui";
import { currentFeatures, featuresLive, setFeatures, tellFeatures } from "@mint/client/features";
import { setSources } from "@mint/client/plugins";
import { THEMES, mintTheme } from "@mint/client/theme";
import { StageContext, StageRoom, useStageForSheets, type Stage } from "../src/features/apps/stage";
import { FeatureActions, FeatureOpenings } from "../src/features/plugins/actions";
import { FeatureBell, FeatureNewsHost, noticeRoute } from "../src/features/plugins/bell";
import { Blocks } from "../src/features/plugins/blocks";
import { FeatureHomeCards } from "../src/features/plugins/home";
import { FeaturePages } from "../src/features/plugins/page";
import { FeaturePanels, useFeatureTab } from "../src/features/plugins/panel";
import { Companions } from "../src/features/plugins/companion";
import { ArtistParts } from "../src/features/plugins/artist";
import { FeatureSideRows, useFeatureTiles } from "../src/features/plugins/places";
import { FeatureSettings, FeatureSettingsRow } from "../src/features/plugins/settings";
import { FeatureSurface } from "../src/features/plugins/surface";
import { learnSources, recallSources } from "../src/features/sources";
import { LiveContext } from "../src/navigation/live";
import { linkRoute } from "../src/navigation/linkRoute";
import { HttpError } from "../src/services/transport";
import type { Client, Route, ScreenProps } from "../src/types";
import { PageMoves } from "../src/ui/pageHeader";
import { SheetHost, useSheet } from "../src/ui/sheets";
import { coverUrl } from "../src/ui/looks";
import { Text } from "../src/ui/text";
import { applyTheme, colors } from "../src/ui/theme";

jest.mock("expo-audio", () => ({}));
jest.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));

const song = "11111111-1111-4111-8111-111111111111", picture = "/api/plugins/22222222-2222-4222-8222-222222222222/picture?url=a.png&key=b";
const page = (id: string, more: object = {}) => ({ id, name: `Page ${id}`, icon: "flower", menu: false, admin: false, ...more });
const garden = (more: object = {}) => ({ id: "garden", name: "Song Garden", icon: "flower", colors: ["#1f8f5f", "#e8a93a"], on: true, pages: [page("bed", { menu: true }), page("plant"), page("care", { admin: true, name: "The gardens" })], home: true,
  panel: { name: "Plant", icon: "sprout" }, actions: [{ id: "plant", name: "Plant in my garden", icon: "sprout", on: ["song", "album"] }], notices: true, unseen: 2, ...more });
const other = (id: string) => garden({ id, name: `Other ${id}`, panel: null, actions: [], notices: false, unseen: 0 });

type Asked = [method: string, path: string, body?: any];
function fake(answer: (path: string, method: string, body?: any) => unknown, more: Partial<ScreenProps> = {}) {
  const records: Record<string, unknown> = {}, asked: Asked[] = [];
  const client = { server: "https://mint.example", url: (path?: string) => path ?? "", read: (key: string) => records[key], write: (key: string, value: unknown) => { records[key] = value; },
    request: async (path: string, method = "GET", body?: unknown) => { asked.push([method, path, body]); return answer(path, method, body); } } as unknown as Client;
  const player = { play: jest.fn(), enqueue: jest.fn(), position: 0, duration: 0 };
  return { asked, records, client, player, screen: { client, go: jest.fn(), notify: jest.fn(), like: jest.fn(), actions: jest.fn(), liked: new Set(), downloads: [], offline: false, route: { kind: "plugin", id: "garden", page: "bed" }, player, ...more } as unknown as ScreenProps };
}
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); });
const show = (element: React.ReactElement, live?: object) => render(<LiveContext.Provider value={live as never ?? null}><SheetHost>{element}</SheetHost></LiveContext.Provider>);
const path = (asked: Asked[], part: string) => asked.filter(([, at]) => at.includes(part));
function blocks(list: unknown[], screen = fake(() => ({})).screen, live?: object) {
  setFeatures({ features: [garden()] });
  return show(<FeatureSurface screen={screen} feature={currentFeatures()[0]!} from={{ place: "page", page: "bed" }}><Blocks blocks={readPanel({ blocks: list }).blocks} /></FeatureSurface>, live);
}
const shut = () => act(() => { setFeatures({}); setSources(null); applyTheme(mintTheme); });
afterEach(() => { shut(); jest.restoreAllMocks(); jest.useRealTimers(); });

it("draws each of the fifteen blocks with this app's own parts", () => {
  blocks([{ kind: "hero", kicker: "Song Garden", title: "Ada’s garden", text: "12 plants", picture, buttons: [{ label: "Water", tone: "main", tap: { act: "water" } }] },
    { kind: "heading", title: "Diary", button: { label: "More", tap: { page: "plant" } } }, { kind: "text", text: "Grown **slowly**" }, { kind: "notice", tone: "danger", title: "Frost", text: "Cover your plants." },
    { kind: "scene", picture, ratio: 1.6, alt: "A bed", spots: [{ x: 0.2, y: 0.5, w: 0.1, h: 0.3, label: "Tulip, in bloom", tap: { page: "plant" } }] }, { kind: "stats", stats: [{ value: "12", label: "plants" }] },
    { kind: "progress", label: "To bloom", value: 0.6 }, { kind: "tabs", tabs: [{ name: "Bed", page: "bed" }, { name: "Plant", page: "plant" }] }]);
  ui.getByRole("header", { name: "Ada’s garden" });
  for (const label of ["Water", "More", "Tulip, in bloom"]) ui.getByRole("button", { name: label });
  for (const text of ["Song Garden", "12 plants", "Diary", "slowly", "Cover your plants.", "12", "plants"]) ui.getByText(text);
  expect(ui.getByLabelText("A bed").props.style).toContainEqual({ aspectRatio: 1.6 });
  expect(ui.getByRole("progressbar").props.accessibilityValue.now).toBe(60);
  expect(ui.getByRole("button", { name: "Bed" }).props.accessibilityState.selected).toBe(true);
  ui.unmount();
  blocks([{ kind: "cards", title: "Growing", as: "shelf", cards: [{ title: "Tulip", text: "Bud", badge: "New", picture, tap: { page: "plant" } }, { title: "Rose", icon: "flower" }] }, { kind: "cards", as: "grid", cards: [{ title: "Aster", icon: "flower", tap: { page: "plant" } }] },
    { kind: "cards", as: "feature", cards: [{ kicker: "This week", title: "Bouquet", tap: { act: "tie" } }] }, { kind: "rows", title: "Plants", rows: [{ title: "Fern", text: "Bud", value: "Day 3", tap: { page: "plant" } }, { title: "Keep warm", switch: { on: true, act: "warm" } }] },
    { kind: "songs", title: "Thirsty", numbered: true, songs: [{ track: { id: song, title: "Clair de Lune", artist: "Claude Debussy", seconds: 300 }, note: "6 days" }] }, { kind: "bars", title: "Waterings", bars: [{ label: "Mon", value: 2, text: "2 waterings" }, { label: "Tue", value: 4 }] },
    { kind: "buttons", buttons: [{ label: "Dig up", tone: "danger", tap: { act: "dig" } }] }, { kind: "empty", icon: "sprout", title: "Nothing here yet", text: "Finish any song." }, { kind: "hologram", title: "Later" }, { kind: "form", act: "x", button: "Go", fields: [{ id: "a", kind: "text", label: "A" }] }]);
  for (const label of ["Tulip, New", "Aster", "Bouquet. This week", "Fern, Bud, Day 3", "Clair de Lune, Claude Debussy", "Mon: 2 waterings", "Dig up", "Go"]) ui.getByRole("button", { name: label });
  ui.getByText("6 days · Claude Debussy"); ui.getByText("Nothing here yet"); ui.getByText("Rose");
  expect(ui.getByLabelText("Keep warm").props.value).toBe(true);
  fireEvent.press(ui.getByLabelText("Mon: 2 waterings")); ui.getByText("Mon: 2 waterings");
  expect(ui.queryByText("Later")).toBeNull();
  ui.unmount();
  blocks([{ kind: "heading", title: "In bloom" }, { kind: "cards", as: "shelf", cards: [{ title: "Tulip", icon: "flower" }] }]);
  ui.getByText("Tulip"); expect(ui.getAllByRole("header")).toHaveLength(1);
});

it("draws each field, checks them, and keeps a message under its own", async () => {
  const { screen, asked } = fake(() => { throw new HttpError(422, "That name is taken.", "a"); });
  blocks([{ kind: "form", act: "save", with: { plant: "p1" }, button: "Save", fields: [{ id: "a", kind: "text", label: "Name", value: "Ada", help: "Only you see it." }, { id: "b", kind: "text", long: true, label: "Story" }, { id: "c", kind: "number", label: "Days", min: 1, max: 9, value: 3 }, { id: "d", kind: "slider", label: "Size", min: 0, max: 10, value: 4 },
    { id: "e", kind: "choice", label: "Day", value: "sun", options: [{ value: "sat", label: "Saturday" }, { value: "sun", label: "Sunday" }] }, { id: "f", kind: "switch", label: "Wrap", value: true }, { id: "g", kind: "time", label: "At", value: "09:30" }, { id: "h", kind: "secret", label: "Key", saved: true }] }], screen);
  expect(ui.getByLabelText("Key").props).toMatchObject({ secureTextEntry: true, placeholder: "Saved. Write a new one to change it." });
  ui.getByText("Only you see it."); ui.getByLabelText("Story"); ui.getByLabelText("Size");
  fireEvent.changeText(ui.getByLabelText("Days"), "40");
  fireEvent.press(ui.getByText("Save"));
  ui.getByText("Choose a number from 1 to 9.");
  expect(asked).toEqual([]);
  fireEvent.changeText(ui.getByLabelText("Days"), "4"); fireEvent.press(ui.getByText("Saturday")); fireEvent(ui.getByLabelText("Wrap"), "valueChange", false); fireEvent.changeText(ui.getByLabelText("At"), "7:15");
  fireEvent.press(ui.getByText("Save"));
  await settle();
  expect(asked).toHaveLength(1);
  expect(asked[0]![2]).toMatchObject({ act: "save", with: { plant: "p1" }, input: { a: "Ada", c: 4, d: 4, e: "sat", f: false, g: "07:15" }, from: { place: "page", page: "bed" } });
  ui.getByText("That name is taken."); expect(ui.queryByText("Only you see it.")).toBeNull();
  expect(ui.getByLabelText("Days").props.value).toBe("4");
});

it("presses once, asks first, and moves a refused switch back", async () => {
  let release: (value: unknown) => void = () => {};
  const { screen, asked } = fake((_, __, body) => { if (body.act === "warm") throw new HttpError(422, "The sun has gone down."); return body.act === "water" ? new Promise(done => { release = done; }) : { say: "Gone.", do: [{ page: "bed" }] }; });
  const alert = jest.spyOn(Alert, "alert").mockImplementation(() => {});
  blocks([{ kind: "buttons", buttons: [{ label: "Water", tap: { act: "water" } }, { label: "Dig up", tap: { act: "dig", ask: { title: "Dig it up?", yes: "Dig up", danger: true } } }] }, { kind: "rows", rows: [{ title: "Keep warm", switch: { on: true, act: "warm" } }] }], screen);
  fireEvent.press(ui.getByText("Water")); fireEvent.press(ui.getByText("Water")); await settle();
  expect(asked).toHaveLength(1);
  expect(ui.getByRole("button", { name: "Water" }).props.accessibilityState.busy).toBe(true);
  release({ say: "Watered." }); await settle();
  expect(screen.notify).toHaveBeenCalledWith("Watered.", undefined, "Open");
  fireEvent.press(ui.getByText("Water")); await settle(); expect(asked).toHaveLength(2); release({}); await settle();
  const pick = async (text: string) => { const [, , buttons] = alert.mock.lastCall!; await act(async () => { buttons!.find(button => button.text === text)!.onPress!(); }); await settle(); };
  fireEvent.press(ui.getByText("Dig up")); await settle(); expect(alert.mock.lastCall![0]).toBe("Dig it up?"); await pick("Cancel");
  expect(asked).toHaveLength(2);
  fireEvent.press(ui.getByText("Dig up")); await settle(); await pick("Dig up");
  expect(asked).toHaveLength(3); expect(screen.go).toHaveBeenCalledWith(expect.objectContaining({ kind: "plugin", id: "garden", page: "bed" }));
  fireEvent(ui.getByLabelText("Keep warm"), "valueChange", false); await settle();
  expect(asked[3]![2].input).toEqual({ on: false });
  expect(ui.getByLabelText("Keep warm").props.value).toBe(true); ui.getByText("The sun has gone down.");
});

it("keeps a creature beside the player that says each thing once and answers a tap", async () => {
  const pet = { name: "Pip", about: "Pip is well.", frames: ["(o.o)", "(-.-)"], happy: ["(^.^)"], pace: 600, say: { id: "1", text: "I like this one." }, tap: { act: "pet" }, buttons: [{ label: "Visit", tap: { page: "plant" } }] };
  const { screen, asked } = fake((path, method) => path.includes("/companion") ? { companion: pet } : method === "POST" ? { say: "Purr." } : {});
  setFeatures({ features: [garden({ companion: true })] });
  show(<Companions screen={screen} above={120} />); await settle();
  ui.getByText("I like this one."); ui.getByText("(o.o)", { includeHiddenElements: true }); expect(ui.queryByText("Visit")).toBeNull();
  fireEvent.press(ui.getByLabelText("Pip. Pip is well.")); await settle();
  ui.getByText("(^.^)", { includeHiddenElements: true }); ui.getByText("Purr."); expect(screen.notify).not.toHaveBeenCalled();
  expect(asked.find(([method]) => method === "POST")![2]).toMatchObject({ act: "pet", from: { place: "companion" } });
  fireEvent.press(ui.getByRole("button", { name: "Visit" })); await settle();
  expect((screen.go as jest.Mock).mock.calls[0]![0]).toMatchObject({ kind: "plugin", page: "plant" });
  ui.unmount(); show(<Companions screen={screen} above={120} />); await settle(); expect(ui.queryByText("I like this one.")).toBeNull();
  ui.unmount(); show(<Companions screen={screen} above={120} open="garden" />); await settle(); expect(ui.queryByText("(o.o)", { includeHiddenElements: true })).toBeNull();
  ui.unmount(); blocks([{ kind: "companion", companion: pet }]); ui.getByText("(o.o)", { includeHiddenElements: true }); ui.getByText("I like this one.");
});

it("does every other tap itself", async () => {
  const { screen, player, asked } = fake(path => path.endsWith("?page=0") ? { revision: 3 } : { id: "list" }), track = { track: { id: song, title: "One", artist: "A", seconds: 60 } };
  const share = jest.spyOn(Share, "share").mockResolvedValue({ action: "sharedAction" }), link = jest.spyOn(Linking, "openURL").mockResolvedValue(true), alert = jest.spyOn(Alert, "alert").mockImplementation(() => {});
  const taps: Record<string, unknown> = { Page: { page: "plant", item: "p1" }, Liked: { open: "liked" }, Album: { album: "al_WyJhIiwgImIiXQ" }, Artist: { artist: "UCplugin_abcdefghij_-12345678" }, Web: { web: "https://example.org/a" }, Play: { play: [track] }, Queue: { queue: [track] },
    Keep: { playlist: { name: "Mine", songs: [song] } }, Copy: { copy: "Roses" }, Link: { link: "bed" }, Sheet: { sheet: { title: "Rain", blocks: [{ kind: "text", text: "It falls at night." }] } } };
  const all = Object.entries(taps).map(([label, tap]) => ({ label, tap }));
  blocks([0, 4, 8].map(at => ({ kind: "buttons", buttons: all.slice(at, at + 4) })), screen);
  for (const label of Object.keys(taps)) { fireEvent.press(ui.getByRole("button", { name: label })); await settle(); }
  expect((screen.go as jest.Mock).mock.calls.map(([route]: [Route]) => [route.kind, route.id, route.page, route.item])).toEqual([["plugin", "garden", "plant", "p1"], ["likes", undefined, undefined, undefined], ["album", "al_WyJhIiwgImIiXQ", undefined, undefined], ["artist", "UCplugin_abcdefghij_-12345678", undefined, undefined]]);
  expect(link).not.toHaveBeenCalled();
  expect(alert.mock.lastCall![0]).toBe("Open example.org?"); await act(async () => { alert.mock.lastCall![2]![1]!.onPress!(); }); expect(link).toHaveBeenCalledWith("https://example.org/a");
  expect(player.play).toHaveBeenCalledWith([expect.objectContaining({ id: song, duration: 60000 })], 0); expect(player.enqueue).toHaveBeenCalledWith(expect.objectContaining({ id: song }));
  expect(asked.find(([method]) => method === "PATCH")![2]).toMatchObject({ trackIds: [song] });
  expect((screen.notify as jest.Mock).mock.calls.map(([said]) => said)).toEqual(["“Mine” is in Your Library"]);
  expect(share.mock.calls.map(([{ message }]: any) => message)).toEqual(["Roses", "https://mint.example/app/plugin/garden/bed"]);
  ui.getByText("Rain"); ui.getByText("It falls at night.");
});

it("moves a live bar with the song and asks nobody", () => {
  const bar = [{ kind: "progress", label: "Growing", live: { from: 0.5, to: 1 } }], { screen, asked } = fake(() => ({}));
  blocks(bar, screen, { player: { position: 30, duration: 60 } });
  expect(ui.getByRole("progressbar").props.accessibilityValue.now).toBe(75); expect(asked).toEqual([]);
});

const bed = (title: string, more: object = {}) => ({ title: "Bed", blocks: [{ kind: "hero", title }, { kind: "tabs", tabs: [{ name: "Bed", page: "bed" }, { name: "Plant", page: "plant" }] }, { kind: "buttons", buttons: [{ label: "Water", tap: { act: "water" } }, { label: "Copy", tap: { copy: "x" } }] }], ...more });

it("loads a page again when the plugin says so, and keeps it when that fails", async () => {
  let answer: () => unknown = () => bed("Ada’s garden");
  const { screen, asked } = fake(path => path.includes("/plant?") ? { title: "Plant", blocks: [{ kind: "text", text: "A tulip" }] } : answer());
  setFeatures({ features: [garden()] });
  show(<FeaturePages screen={screen} />); await settle();
  ui.getByText("Ada’s garden"); expect(asked[0]![1]).toMatch(/^\/api\/features\/garden\/screen\/bed\?ui=1&look=plain&light=0&wide=0$/);
  jest.useFakeTimers();
  const news = async (data: unknown) => { act(() => { tellFeatures(data); }); await act(async () => { await jest.advanceTimersByTimeAsync(200); }); };
  answer = () => bed("Ada’s meadow");
  await news({ id: "garden", changed: ["plant"] }); expect(asked).toHaveLength(1);
  await news({ id: "garden", changed: ["bed"] }); ui.getByText("Ada’s meadow");
  answer = () => { throw new HttpError(424, "Song Garden isn’t answering right now."); };
  await news({ id: "garden", changed: ["bed"] }); ui.getByText("Ada’s meadow"); ui.getByText("Song Garden isn’t answering right now.");
  answer = () => bed("Back again"); fireEvent.press(ui.getByText("Try again")); await act(async () => { await jest.advanceTimersByTimeAsync(10); });
  ui.getByText("Back again"); expect(ui.queryByText("Try again")).toBeNull();
  // Tabs change the page in place.
  fireEvent.press(ui.getByRole("button", { name: "Plant" })); await act(async () => { await jest.advanceTimersByTimeAsync(10); });
  ui.getByText("A tulip"); expect(screen.go).not.toHaveBeenCalled();
});

it("says what Mint has to say itself", async () => {
  setFeatures({ features: [garden()] });
  const open = async (answer: () => unknown, more: Partial<ScreenProps> = {}) => { const made = fake(answer, more); show(<FeaturePages screen={made.screen} />); await settle(); return made; };
  await open(() => { throw new HttpError(424, "Song Garden isn’t answering right now."); }); ui.getByText("Song Garden isn’t answering right now."); ui.getByText("Try again"); ui.unmount();
  await open(() => ({ title: "Bed", blocks: [{ kind: "hologram" }] })); ui.getByText("Update Mint to see this page."); ui.unmount();
  await open(() => new Promise(() => {})); expect(ui.queryByLabelText("Loading")).toBeNull(); await act(async () => { await new Promise(done => setTimeout(done, 350)); }); ui.getByLabelText("Loading"); ui.unmount();
  const { screen } = await open(() => { throw new HttpError(404, "This isn’t here any more."); }); ui.getByText("This isn’t here any more."); fireEvent.press(ui.getByText("Go to Home")); expect(screen.go).toHaveBeenCalledWith({ kind: "home" }); ui.unmount();
  act(() => setFeatures({ features: [garden({ on: false })] })); await open(() => bed("x")); ui.getByText("This isn’t here any more.");
});

it("shows the saved page offline, with what needs the plugin dimmed", async () => {
  setFeatures({ features: [garden()] });
  const { screen, records, asked } = fake(() => { throw new Error("Connect to Mint to do this."); }, { offline: true });
  records["get:/api/features/garden/screen/bed?ui=1&look=plain&light=0&wide=0"] = bed("Ada’s garden");
  show(<FeaturePages screen={screen} />);
  ui.getByText("Ada’s garden"); await settle();
  expect(ui.queryByText("Try again")).toBeNull();
  const before = asked.length, dim = (label: string) => JSON.stringify(ui.getByRole("button", { name: label }).props.style).includes("0.45");
  expect([dim("Water"), dim("Copy")]).toEqual([true, false]);
  fireEvent.press(ui.getByText("Water")); expect(screen.notify).toHaveBeenCalledWith("Connect to Mint to do this."); expect(asked).toHaveLength(before);
});

const Tab = () => <Text>{useFeatureTab()?.label ?? "no tab"}</Text>;
const Tiles = () => <>{useFeatureTiles().map(({ key, label }) => <Text key={key}>{label}</Text>)}</>;
const side = { place: {}, placeOn: {}, placeText: {} }, sideColors = { text: "#ffffff", muted: "#aaaaaa", lit: "#00ff00" };
it("leaves a Mint without features as it was", () => {
  const { screen, client, asked } = fake(() => ({}));
  learnSources(client, { user: { role: "user" } });
  show(<><Tiles /><FeatureSideRows go={screen.go} styles={side} colors={sideColors} /><FeatureHomeCards screen={screen} /><FeatureBell screen={screen} /><FeaturePanels screen={screen} /><FeatureSettingsRow go={screen.go} /><FeatureActions screen={screen} kind="song" id={song} title="One" close={() => {}} /><Tab /></>);
  expect(ui.getAllByText(/./).map(node => node.props.children)).toEqual(["no tab"]); expect(asked).toEqual([]);
});

it("finds room for one, three and five, and keeps one turned off in Settings only", async () => {
  const { screen } = fake(() => ({ cards: [] })), rows = () => ui.queryAllByRole("button").map(node => node.props.accessibilityLabel);
  setFeatures({ features: [garden(), other("b"), other("c")] });
  show(<FeatureSideRows go={screen.go} styles={side} colors={sideColors} />);
  expect(rows()).toEqual(["Song Garden", "Other b", "Other c"]); ui.getByLabelText("New messages");
  show(<FeatureSideRows go={screen.go} styles={side} colors={sideColors} open={{ kind: "plugin", id: "b", page: "plant" }} />);
  expect(ui.queryAllByRole("button").filter(node => node.props.accessibilityState?.selected).map(node => node.props.accessibilityLabel)).toEqual(["Other b"]);
  // One with two entries is marked at the one that is open.
  act(() => setFeatures({ features: [garden({ pages: [page("bed", { menu: true }), page("plant", { menu: true })] }), other("b")] }));
  show(<FeatureSideRows go={screen.go} styles={side} colors={sideColors} open={{ kind: "plugin", id: "garden", page: "plant" }} />);
  expect(ui.queryAllByRole("button").filter(node => node.props.accessibilityState?.selected).map(node => node.props.accessibilityLabel)).toEqual(["Page plant"]);
  show(<FeatureSideRows go={screen.go} styles={side} colors={sideColors} />);
  act(() => setFeatures({ features: [garden(), other("b"), other("c"), other("d"), other("e")] }));
  expect(rows()).toEqual(["Song Garden", "Other b", "Other c", "More"]);
  fireEvent.press(ui.getByLabelText("More")); fireEvent.press(ui.getByLabelText("Other e")); expect(screen.go).toHaveBeenCalledWith({ kind: "plugin", id: "e", page: "bed", item: undefined, title: "Other e" });
  act(() => setFeatures({ features: [garden({ on: false })] })); expect(rows()).toEqual([]); ui.unmount();
  show(<><Tab /><FeatureBell screen={screen} /><FeatureSettingsRow go={screen.go} /></>); ui.getByText("no tab"); ui.getByText("Plugins"); expect(ui.queryByLabelText(/Messages/)).toBeNull(); await settle();
});

it("remembers features for the next start, and asks the session when the list changes", async () => {
  const { client, screen, asked } = fake(() => ({ features: [garden(), other("b")], user: { role: "admin" } }));
  learnSources(client, { features: [garden()], user: { role: "user" } }); setFeatures({}); recallSources(client);
  expect(currentFeatures().map(({ id }) => id)).toEqual(["garden"]);
  const go = jest.fn(); render(<FeatureNewsHost client={client} notify={screen.notify} go={go} />);
  act(() => { tellFeatures({ list: true }); }); await settle();
  expect(asked.map(([, at]) => at)).toEqual(["/api/browser-auth/session"]); expect(currentFeatures()).toHaveLength(2);
  act(() => { tellFeatures({ id: "garden", notice: { id: 5, title: "Robin watered it", text: "In bloom", page: "plant", item: "p1" } }); });
  const [said, press, label] = (screen.notify as jest.Mock).mock.lastCall!; expect([said, label]).toEqual(["Robin watered it · In bloom", "Open"]);
  press(); expect(go).toHaveBeenCalledWith(expect.objectContaining({ kind: "plugin", page: "plant", item: "p1" })); expect(currentFeatures()[0]!.unseen).toBe(3);
  expect(noticeRoute({ feature: "nobody" })).toBeUndefined(); expect(noticeRoute({ feature: "b" })).toMatchObject({ page: "bed" });
});

it("shows messages behind the bell and counts them as seen", async () => {
  setFeatures({ features: [garden()] });
  const { screen, asked } = fake(() => ({ notices: [{ id: 2, feature: "garden", title: "In bloom", page: "plant", item: "p1", seen: false, at: new Date().toISOString() }] }));
  show(<FeatureBell screen={screen} />); fireEvent.press(ui.getByLabelText("Messages (2 new)")); await settle();
  expect(path(asked, "/seen")).toHaveLength(1); ui.getByLabelText("Messages"); ui.getByText("Song Garden · just now");
  fireEvent.press(ui.getByLabelText("In bloom, New")); expect(screen.go).toHaveBeenCalledWith(expect.objectContaining({ page: "plant", item: "p1" }));
});

it("adds cards to Home, or nothing when a plugin is silent", async () => {
  setFeatures({ features: [garden()] });
  const { screen } = fake(() => ({ cards: [{ feature: "garden", card: { title: "A tulip is in bloom", tap: { page: "bed" } } }, { feature: "gone", card: { title: "Ghost" } }] }));
  show(<FeatureHomeCards screen={screen} />); await settle(); fireEvent.press(ui.getByText("A tulip is in bloom")); expect(screen.go).toHaveBeenCalled(); expect(ui.queryByText("Ghost")).toBeNull(); ui.unmount();
  show(<FeatureHomeCards screen={screen} alone />); await settle(); ui.getByText("A tulip is in bloom"); ui.unmount();
  show(<FeatureHomeCards alone screen={fake(() => { throw new HttpError(424, "no"); }).screen} />); await settle(); expect(ui.queryAllByText(/./)).toEqual([]);
});

it("keeps the panel while the next song loads", async () => {
  setFeatures({ features: [garden(), garden({ id: "quiz", name: "Quiz", panel: { name: "Quiz", icon: "game" } })] });
  let hold = false;
  const made = fake(path => hold ? new Promise(() => {}) : path.includes("/quiz/") ? { blocks: [] } : { blocks: [{ kind: "text", text: "A bud" }] }), at = (id?: string) => ({ ...made.screen, player: { ...made.player, current: id && { id } } }) as unknown as ScreenProps;
  const view = show(<><Tab /><FeaturePanels screen={at(song)} /></>); await settle(); ui.getByText("More"); ui.getByText("A bud");
  fireEvent.press(ui.getByText("Quiz")); await settle(); ui.getByText("Nothing here for this song."); fireEvent.press(ui.getByText("Plant")); await settle();
  hold = true; view.rerender(<LiveContext.Provider value={null}><SheetHost><><Tab /><FeaturePanels screen={at(song.replace(/^1/, "2"))} /></></SheetHost></LiveContext.Provider>); await settle(); ui.getByText("A bud");
});

it("shows what plugins know about an artist, and nothing when they have nothing to say", async () => {
  const concerts = (more: object = {}) => garden({ id: "concerts", name: "Concerts", artist: true, ...more });
  setFeatures({ features: [garden(), concerts()] });
  const { screen, asked } = fake(() => ({ blocks: [{ kind: "heading", title: "Upcoming concerts" }, { kind: "rows", rows: [{ title: "Oslo", badge: "Canceled" }] }] }));
  show(<ArtistParts screen={screen} name="Sigur Rós & Co" />); await settle(); ui.getByText("Upcoming concerts"); ui.getByText("Oslo"); ui.getByText("Canceled"); ui.unmount();
  expect(asked.map(([, path]) => path)).toEqual([expect.stringMatching(/^\/api\/features\/concerts\/artist\?name=Sigur%20R%C3%B3s%20%26%20Co&ui=1&look=/)]);
  for (const answer of [() => ({ blocks: [] }), () => { throw new HttpError(424, "no"); }]) { show(<ArtistParts screen={fake(answer).screen} name="Ada" />); await settle(); expect(ui.queryAllByText(/./)).toEqual([]); ui.unmount(); }
  setFeatures({ features: [concerts({ on: false })] }); const off = fake(() => ({ blocks: [] })); show(<ArtistParts screen={off.screen} name="Ada" />); await settle(); expect(off.asked).toEqual([]);
});

it("adds entries to the menus of saved songs and of albums", async () => {
  setFeatures({ features: [garden()] });
  const { screen, asked } = fake((path, method) => method === "POST" ? { say: "Planted." } : path.includes("kind=album") ? { items: [{ id: song }] } : { tracks: [{ library: { trackId: song } }, { title: "Elsewhere" }] }), close = jest.fn();
  const menu = (kind: "song" | "album", id: string) => show(<FeatureActions screen={screen} kind={kind} id={id} title="One" close={close} />);
  menu("song", "yt:abc"); expect(ui.queryByText("Plant in my garden")).toBeNull(); ui.unmount();
  for (const [kind, id] of [["song", song], ["album", "al_WyJBIiwiQiJd"], ["album", "MPREb_abc123"]] as const) {
    menu(kind, id); fireEvent.press(ui.getByText("Plant in my garden")); await settle(); await settle();
    expect(asked.at(-1)).toEqual(["POST", expect.stringMatching(/^\/api\/features\/garden\/act\?ui=1&look=/), expect.objectContaining({ act: "plant", from: { place: "menu" }, about: { kind, id, title: "One", songs: [song] } })]); ui.unmount();
  }
  expect(close).toHaveBeenCalledTimes(3); expect(screen.notify).toHaveBeenCalledWith("Planted.", undefined, "Open");
});

it("sets a feature up, and only administrators look after it", async () => {
  let mine = { on: true, notices: true, knows: ["Learns which songs you finish."], fields: [{ id: "auto", kind: "switch", label: "Plant by itself", value: true }, { id: "name", kind: "text", label: "Name", value: "Garden" }] };
  const { screen, client, asked } = fake((path, method, body) => { if (path.endsWith("/session")) return { features: [garden({ on: mine.on })], user: { role: "user" } }; if (method === "PUT") mine = { ...mine, ...body, fields: mine.fields.map(field => ({ ...field, value: body.values?.[field.id] ?? field.value })) }; return mine; }, { route: { kind: "plugins" } as Route });
  learnSources(client, { features: [garden()], user: { role: "user" } });
  const view = show(<FeatureSettings screen={screen} />); await settle(); ui.getByText("Learns which songs you finish."); expect(ui.queryByText("The gardens")).toBeNull();
  fireEvent(ui.getByLabelText("Plant by itself"), "valueChange", false); await settle(); expect(asked.at(-1)).toEqual(["PUT", "/api/features/garden/settings", { values: { auto: false } }]); expect(ui.getByLabelText("Plant by itself").props.value).toBe(false);
  fireEvent.changeText(ui.getByLabelText("Name"), "Meadow"); fireEvent.press(ui.getByText("Save")); await settle(); expect(asked.at(-1)![2]).toEqual({ values: { name: "Meadow" } });
  const alert = jest.spyOn(Alert, "alert").mockImplementation(() => {}); fireEvent.press(ui.getByText("Erase my data")); expect(alert.mock.lastCall![0]).toBe("Erase your data in Song Garden?"); expect(path(asked, "/erase")).toHaveLength(0);
  await act(async () => { alert.mock.lastCall![2]![1]!.onPress!(); }); await settle(); expect(path(asked, "/erase")).toHaveLength(1);
  fireEvent(ui.getByLabelText("Use Song Garden"), "valueChange", false); await settle(); expect(currentFeatures()[0]!.on).toBe(false); expect(ui.queryByLabelText("Name")).toBeNull(); view.unmount();
  mine.on = true; act(() => learnSources(client, { features: [garden()], user: { role: "admin" } })); show(<FeatureSettings screen={screen} />); await settle(); fireEvent.press(ui.getByText("The gardens")); expect(screen.go).toHaveBeenCalledWith(expect.objectContaining({ page: "care" }));
});

it("opens links to a page, and asks for pictures as the theme shows them", () => {
  setFeatures({ features: [garden()] });
  expect(linkRoute({ host: "mint.example", kind: "plugin", id: "garden", page: "plant", item: "p1" })).toEqual({ kind: "plugin", id: "garden", page: "plant", item: "p1", title: "Song Garden" });
  expect(coverUrl(picture)).toBe(picture); applyTheme(THEMES.find(({ id }) => id === "pocket")!.theme); expect(coverUrl(picture)).toContain(`${picture}&look=`);
});

it("draws features only with the theme's own colours and fonts", () => {
  const folder = join(__dirname, "../src/features/plugins");
  for (const name of readdirSync(folder)) {
    const source = readFileSync(join(folder, name), "utf8");
    expect([name, /["'`]#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(|fontFamily/i.exec(source)]).toEqual([name, null]);
    for (const { id } of THEMES) if (id !== "mint") expect([name, source.includes(`"${id}"`)]).toEqual([name, false]);
  }
});

it("looks again when the live connection was away", async () => {
  setFeatures({ features: [garden()] });
  const { screen, asked } = fake(() => ({ title: "Bed", blocks: [{ kind: "text", text: "A bud" }] }));
  jest.useFakeTimers(); show(<FeaturePages screen={screen} />); await settle();
  featuresLive(true); act(() => { jest.advanceTimersByTime(300); }); await settle(); expect(asked).toHaveLength(1);
  featuresLive(false); act(() => { featuresLive(true); jest.advanceTimersByTime(300); }); await settle(); expect(asked).toHaveLength(2);
});

it("says which of its pages is open, and leaves one that is gone", async () => {
  setFeatures({ features: [garden()] });
  const { screen } = fake((_, method) => method === "POST" ? { do: [{ page: "bed", instead: true }] } : { title: "Bed", blocks: [{ kind: "tabs", tabs: [{ name: "One", page: "bed" }, { name: "Two", page: "plant", item: "p1" }] }, { kind: "buttons", buttons: [{ label: "Dig up", tap: { act: "dig" } }] }] });
  const moves = { turn: jest.fn(), instead: jest.fn() };
  show(<PageMoves.Provider value={moves}><FeaturePages screen={screen} /></PageMoves.Provider>); await settle();
  fireEvent.press(ui.getByText("Two")); await settle(); expect(moves.turn).toHaveBeenCalledWith({ page: "plant", item: "p1" });
  fireEvent.press(ui.getByText("Dig up")); await settle(); expect(moves.instead).toHaveBeenCalledWith(expect.objectContaining({ kind: "plugin", id: "garden", page: "bed" })); expect(screen.go).not.toHaveBeenCalled();
});

it("empties a saved field, takes a secret away only when asked, and locks nothing meanwhile", async () => {
  const fields = [{ id: "many", kind: "number", label: "Many", min: 1, max: 9, value: 4 }, { id: "word", kind: "secret", label: "Word", saved: true }, { id: "auto", kind: "switch", label: "Auto", value: true }];
  let release: () => void = () => {};
  const { screen, client, asked } = fake((_, method) => method === "PUT" ? new Promise(done => { release = () => done({ on: true, notices: true, knows: [], fields }); }) : { on: true, notices: true, knows: [], fields }, { route: { kind: "plugins" } as Route });
  learnSources(client, { features: [garden()], user: { role: "user" } });
  show(<FeatureSettings screen={screen} />); await settle();
  fireEvent.changeText(ui.getByLabelText("Word"), "a"); fireEvent.changeText(ui.getByLabelText("Word"), ""); fireEvent.changeText(ui.getByLabelText("Many"), "");
  fireEvent.press(ui.getByText("Save")); await settle();
  expect(asked.at(-1)![2]).toEqual({ values: { many: null } });
  expect(ui.getByLabelText("Many").props.editable).not.toBe(false);
  fireEvent(ui.getByLabelText("Auto"), "valueChange", false); fireEvent.press(ui.getByLabelText("Remove: Word")); await settle();
  expect(path(asked, "/settings").filter(([method]) => method === "PUT")).toHaveLength(1);
  await act(async () => release()); await settle(); expect(asked.at(-1)![2]).toEqual({ values: { auto: false } });
  await act(async () => release()); await settle(); expect(ui.getByLabelText("Word").props.placeholder).toBe("Goes away when you save.");
  fireEvent.press(ui.getByText("Save")); await settle(); expect(asked.at(-1)![2]).toMatchObject({ values: { word: null } });
  await act(async () => release()); await settle(); ui.getByLabelText("Remove: Word");
});

it("tells a warning from danger in every theme, and tries again with a finger's width", async () => {
  for (const { theme } of THEMES) { act(() => applyTheme(theme)); expect(colors.warn).not.toBe(colors.danger); }
  act(() => applyTheme(mintTheme));
  setFeatures({ features: [garden()] });
  let down = false;
  const { screen } = fake(() => { if (down) throw new HttpError(424, "Not now."); return { title: "Bed", blocks: [{ kind: "text", text: "A bud" }] }; });
  jest.useFakeTimers(); show(<FeaturePages screen={screen} />); await settle();
  down = true; act(() => { tellFeatures({ id: "garden", changed: ["bed"] }); jest.advanceTimersByTime(300); }); await settle();
  ui.getByText("A bud"); expect(ui.getByRole("button", { name: "Try again" }).props.style).toMatchObject({ minHeight: 44, minWidth: 44 });
});

it("offers what a page takes from a song in its menu, which lies outside of the stage", async () => {
  setFeatures({ features: [garden({ actions: [{ id: "seed", name: "Start a garden from this song", icon: "sprout", on: ["song"], opens: "bed" }] })] });
  const tap = jest.fn(), stage: Stage = { able: true, sound: null, open() {}, tap, dj: async () => false, ask() {} };
  const Menu = () => { const sheet = useSheet(); return <Text onPress={() => sheet(close => <FeatureOpenings kind="song" id={song} title="Tulip" close={close} />)}>Menu</Text>; };
  const Staged = ({ able }: { able: boolean }) => { const now = React.useMemo(() => ({ ...stage, able }), [able]); useStageForSheets(now); return <StageContext.Provider value={now}><Menu /></StageContext.Provider>; };
  const all = (able: boolean) => <StageRoom><SheetHost><Staged able={able} /></SheetHost></StageRoom>, { rerender } = render(all(false));
  fireEvent.press(ui.getByText("Menu")); await settle(); expect(ui.queryByText("Start a garden from this song")).toBeNull();
  rerender(all(true)); await settle(); fireEvent.press(ui.getByText("Start a garden from this song"));
  expect(tap).toHaveBeenCalledWith("garden", { action: "seed", page: "bed", about: { kind: "song", id: song, title: "Tulip", songs: [song] } });
});
