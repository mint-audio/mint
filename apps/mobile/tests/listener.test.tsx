import React from "react";
import { NavigationContainer, useIsFocused } from "@react-navigation/native";
import { Alert, FlatList, Linking, Share, Platform, RefreshControl } from "react-native";
import { act, fireEvent, fireEventAsync, render, screen, waitFor } from "@testing-library/react-native";
import { SafeAreaProvider } from "react-native-safe-area-context";
import * as Secure from "expo-secure-store";
import * as FS from "expo-file-system/legacy";
import { fetch as nativeFetch } from "expo/fetch";
import NetInfo from "@react-native-community/netinfo";
import { connect, DATA_SAVER, restore } from "../src/services/client";
import Welcome from "../src/screens/WelcomeScreen";
import { RouteScreen as Discover } from "../src/screens";
import { Downloads } from "../src/screens/DownloadsScreen";
import { TrackRow } from "../src/ui/rows";
import { Devices } from "../src/screens/DevicesScreen";
import { Account } from "../src/screens/SettingsScreen";
import { UpdateCard } from "../src/features/settings/update";
import { Songs } from "../src/screens/CollectionScreen";
import { LyricsView, Queue } from "../src/features/player/panels";
import { Songs as SongList } from "../src/features/discover/SongList";
import { Actions } from "../src/ui/trackActions";
import { ImportProvider } from "../src/features/catalog/imports";
import { FollowButton } from "../src/features/discover/SongList";
import type { ScreenProps, Track } from "../src/types";
import Navigation from "../src/navigation/RootNavigator";
import { SheetHost } from "../src/ui/sheets";
import { downloadLists } from "../src/features/library/downloads";
import { listSongs } from "../src/features/library/DownloadButton";
import { PeopleContext } from "../src/features/social/avatar";

jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Ionicons" }));
jest.mock("@react-navigation/native", () => ({ ...jest.requireActual("@react-navigation/native"), useIsFocused: jest.fn(() => true) }));
jest.mock("expo-image", () => ({ Image: "Image" }));
jest.mock("expo-linear-gradient", () => ({ LinearGradient: "Gradient" }));
jest.mock("expo-crypto", () => ({ randomUUID: () => "fixture-scope" }));
jest.mock("../src/features/social/jam", () => ({ useSocialPlayer: (player: unknown) => player, JamContext: require("react").createContext(null),
  asTrack: ({ trackId, title, artist }: Record<string, string>) => ({ id: trackId, title, artist }) }));
jest.mock("expo-audio", () => ({}));
jest.mock("expo-video", () => ({ useVideoPlayer: jest.fn(), VideoView: "VideoView" }));
jest.mock("expo/fetch", () => ({ fetch: jest.fn() }));
jest.mock("expo-file-system", () => ({ Directory: class {}, Paths: { cache: "file:///cache/" } }));
jest.mock("expo-speech", () => ({}));
jest.mock("react-native-safe-area-context", () => require("react-native-safe-area-context/jest/mock").default);
jest.mock("expo-secure-store", () => {
  let data: string | null = null;
  return {
    setItemAsync: async (_key: string, value: string) => { data = value; },
    getItemAsync: async () => data,
    deleteItemAsync: async () => { data = null; },
  };
});
jest.mock("expo-sqlite", () => ({
  openDatabaseSync() {
    const records = new Map();
    return {
      execSync() {},
      getFirstSync: (_sql: string, scope: string, name: string) => records.get(`${scope}:${name}`),
      runSync(sql: string, scope: string, name: string, value: string) {
        if (sql.startsWith("DELETE") && name) records.delete(`${scope}:${name}`);
        else if (sql.startsWith("DELETE")) records.clear();
        else records.set(`${scope}:${name}`, { value });
      },
    };
  },
}));
jest.mock("expo-file-system/legacy", () => ({
  documentDirectory: "file:///device/", cacheDirectory: "file:///cache/", createDownloadResumable: jest.fn(),
  makeDirectoryAsync: jest.fn(), getFreeDiskStorageAsync: async () => 1e10, moveAsync: jest.fn(), deleteAsync: jest.fn(async () => {}),
  downloadAsync: jest.fn(async () => ({ status: 200, headers: { "content-type": "audio/mpeg" } })),
  getInfoAsync: async () => ({ exists: true, size: 4096 }),
}));

const session = {
  user: { id: "user", name: "Listener", email: "listener@example.com" },
  token: "ma_fixture", expiresAt: "2099-01-01T00:00:00Z", server: "https://music.example.com", scope: "fixture-scope",
};
const song = { title: "Test recording", artist: "Listener", id: "10000000-0000-4000-8000-000000000001" };
const original = global.fetch;
const openLink = (Linking.addEventListener as jest.Mock).mock.calls.find(([name]) => name === "url")![1] as (event: { url: string }) => void;
const connection = jest.mocked(NetInfo.addEventListener).mock.calls[0][0];
/** Kept lists on a phone that can always download. */
function keptLists(client: ScreenProps["client"], downloads: Track[] = []) {
  const lists = downloadLists({ read: () => undefined, write: () => {}, saved: () => downloads, songs: listSongs(client).songs,
    download: async track => { downloads.unshift(track); }, size: async () => 4096, remove: async () => {}, notify: () => {} });
  lists.connection(true, false);
  return lists;
}
afterEach(() => { global.fetch = original; jest.clearAllMocks(); });

test("a pasted invite fills in the server, opens the account and signs in", async () => {
  const invite = "a".repeat(43);
  const reply = (status: number, body: unknown) => ({ ok: status < 400, status, json: async () => body });
  const call = global.fetch = jest.fn().mockResolvedValueOnce(reply(410, { error: "This invite was already used." }))
    .mockResolvedValueOnce(reply(200, { ok: true })).mockResolvedValueOnce(reply(200, session));
  const enter = jest.fn();
  render(<Welcome notice="" enter={enter} />);
  fireEvent.changeText(screen.getByLabelText("Mint server"), `Join me ${session.server}/request-access#invite=${invite}`);
  expect(screen.getByLabelText("Mint server").props.value).toBe(session.server);
  fireEvent.changeText(screen.getByLabelText("Name"), "Listener");
  fireEvent.changeText(screen.getByLabelText("Email"), session.user.email);
  await fireEventAsync.press(screen.getByText("Join Mint"));
  expect(screen.getByText("This invite was already used.")).toBeTruthy();
  expect(enter).not.toHaveBeenCalled();
  await fireEventAsync.press(screen.getByText("Join Mint"));
  expect(JSON.parse(call.mock.calls[1][1].body)).toMatchObject({ name: "Listener", invite });
  expect(enter).toHaveBeenCalledWith(session);
});

test("after asking to join, the phone signs in by itself once approved", async () => {
  jest.useFakeTimers();
  try {
    const reply = (status: number, body: unknown) => ({ ok: status < 400, status, json: async () => body });
    global.fetch = jest.fn().mockResolvedValueOnce(reply(200, { ok: true }))
      .mockResolvedValueOnce(reply(403, { error: "Your request is still waiting for approval." })).mockResolvedValueOnce(reply(200, session));
    const enter = jest.fn();
    render(<Welcome notice="" enter={enter} />);
    fireEvent.press(screen.getByText("Join this Mint"));
    fireEvent.changeText(screen.getByLabelText("Mint server"), session.server);
    fireEvent.changeText(screen.getByLabelText("Email"), session.user.email);
    await fireEventAsync.press(screen.getByText("Send request"));
    await fireEventAsync.press(screen.getByText("Check now"));
    expect(screen.getByText("Your request is still waiting for approval.")).toBeTruthy();
    expect(enter).not.toHaveBeenCalled();
    await act(async () => { await jest.advanceTimersByTimeAsync(200_000); });
    expect(enter).toHaveBeenCalledWith(session);
  } finally { jest.useRealTimers(); }
});

test("prepared songs play from the phone, stay for the next time, and never play when they just failed", async () => {
  const id = (n: number) => `10000000-0000-4000-8000-00000000000${n}`;
  const [one, two, three] = [1, 2, 3].map(n => ({ ...song, id: id(n) }));
  const jobs: { id: string; finish(ok: boolean): void; cancelled?: boolean }[] = [];
  (FS.createDownloadResumable as jest.Mock).mockImplementation((uri: string) => {
    let finish = (_ok: boolean) => {};
    const result = new Promise(resolve => { finish = ok => resolve(ok ? { status: 200, headers: { "content-type": "audio/mpeg" } } : undefined); });
    const job = { id: uri.split("/").pop()!.slice(0, 36), finish, cancelled: false };
    jobs.push(job);
    return { downloadAsync: () => result, cancelAsync: async () => { job.cancelled = true; finish(false); } };
  });
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const account = connect(session, jest.fn()), { client } = account;
  client.prepare!([two, three], one);
  client.prepare!([two, three], one);
  await settle();
  expect(jobs.map(job => job.id)).toEqual([two.id]);
  jobs[0].finish(true);
  await settle();
  expect(client.prepared!(two)).toBe(true);
  expect(jobs[1].id).toBe(three.id);
  account.setOffline(true);
  expect((await client.audio(two)).uri).toMatch(/^file:\/\/\/cache\/songs-/);
  account.setOffline(false);
  // The listener skips to the one still on its way: it is streamed, not fetched twice.
  expect((await client.audio(three)).uri).toMatch(/^https:/);
  await settle();
  expect(jobs[1].cancelled).toBe(true);
  expect(jobs).toHaveLength(2);
  client.prepare!([], one);
  await settle();
  expect(client.prepared!(two)).toBe(true);
  // Also after the app was closed, but not for good: the server may have a better copy by then.
  const later = connect(session, jest.fn()).client;
  expect((await later.audio(two)).uri).toMatch(/^file:/);
  const now = jest.spyOn(Date, "now").mockReturnValue(Date.now() + 4 * 86_400_000);
  expect((await later.audio(two)).uri).toMatch(/^https:/);
  now.mockRestore();
  expect((await client.audio(two, true)).uri).toMatch(/^https:/);
  expect(client.prepared!(two)).toBe(false);
});

test("data saver streams a small copy on mobile data only, and the song itself when there is none", async () => {
  const on = (type: string) => connection({ type, details: null } as never);
  const account = connect(session, jest.fn()), { client } = account;
  const address = async (again?: boolean) => (await client.audio(song, again)).uri.split("?")[1];
  const head = jest.mocked(nativeFetch).mockResolvedValue({ ok: true } as never);
  on("cellular");
  expect(await address()).toBe("format=mp3");
  client.write(DATA_SAVER, true);
  expect(await address()).toBe("format=mp3-small");
  expect(await address(true)).toBe("format=mp3");
  head.mockResolvedValueOnce({ ok: false } as never);
  expect(await address()).toBe("format=mp3");
  on("wifi");
  expect(await address()).toBe("format=mp3");
  expect(head).toHaveBeenCalledTimes(2);
  // The next song: an older server refuses the small copy, so the song itself is fetched.
  on("cellular");
  const asked: string[] = [];
  (FS.createDownloadResumable as jest.Mock).mockImplementation((uri: string) => {
    asked.push(uri.split("?")[1]);
    return { downloadAsync: async () => ({ status: asked.length > 1 ? 200 : 400, headers: { "content-type": "audio/mpeg" } }), cancelAsync: async () => {} };
  });
  client.prepare!([song], { ...song, id: "x" });
  await waitFor(() => expect(client.prepared!(song)).toBe(true));
  expect(asked).toEqual(["format=mp3-small", "format=mp3"]);
  on("wifi");
});

test("login validates the server, then saves the returned session but not the password", async () => {
  global.fetch = jest.fn().mockResolvedValue({ status: 200, ok: true, json: async () => session });
  const enter = jest.fn();
  render(<Welcome notice="" enter={enter} />);
  fireEvent.changeText(screen.getByLabelText("Mint server"), "music.example.com");
  fireEvent.changeText(screen.getByLabelText("Email"), session.user.email);
  fireEvent.changeText(screen.getByLabelText("Password"), "fictional");
  await fireEventAsync.press(screen.getByText("Sign in"));
  expect(enter).toHaveBeenCalledWith(session);
  expect(await restore()).toEqual(session);
  expect(await Secure.getItemAsync("mint.listener")).not.toContain("fictional");
});

test("download survives offline restart and selecting it uses local audio; logout purges records", async () => {
  const first = connect(session, jest.fn());
  await first.download(song);
  expect(FS.moveAsync).toHaveBeenCalledTimes(1);
  const second = connect(session, jest.fn());
  second.setOffline(true);
  const play = jest.fn();
  const props = { route: { kind: "downloads" }, client: second.client, downloadSize: second.size, downloads: second.downloads(), lists: keptLists(second.client), liked: new Set(), player: { play } } as unknown as ScreenProps;
  render(<SafeAreaProvider initialMetrics={{ frame: { x: 0, y: 0, width: 375, height: 812 }, insets: { top: 0, bottom: 0, left: 0, right: 0 } }}>
    <Downloads {...props} />
  </SafeAreaProvider>);
  fireEvent.press(screen.getByText(song.title));
  expect(play).toHaveBeenCalledWith([song], 0);
  expect(await second.client.audio(song)).toEqual({ uri: expect.stringMatching(/^file:\/\/\/device\/mint-fixture-scope\//) });
  await second.logout();
  expect(await restore()).toBeNull();
  expect(connect(session, jest.fn()).downloads()).toEqual([]);
});

test("offline history replays once after restart and respects private listening", async () => {
  const first = connect({ ...session, scope: "history" }, jest.fn());
  const event = { eventId: "play", trackId: song.id, startedAt: new Date().toISOString(), listenedMs: 5000, completed: false };
  const path = "/api/music/history";
  global.fetch = jest.fn().mockResolvedValue({ ok: true, status: 200, json: async () => ({ ok: true }) });
  first.setOffline(true);
  await first.client.request(path, "POST", event);
  expect(global.fetch).not.toHaveBeenCalled();
  const second = connect({ ...session, scope: "history" }, jest.fn());
  await Promise.all([second.flushHistory(), second.flushHistory()]);
  expect(global.fetch).toHaveBeenCalledTimes(1);
  expect(global.fetch).toHaveBeenCalledWith(session.server + path, expect.objectContaining({ body: JSON.stringify(event) }));
  expect(second.pendingPlays()).toEqual([]);
  await second.client.request("/api/music/preferences", "PATCH", { privateSession: true });
  second.setOffline(true);
  await second.client.request(path, "POST", event);
  expect(second.pendingPlays()).toEqual([]);
  await second.client.request("/api/browser-auth/session");
  expect(global.fetch).toHaveBeenCalledTimes(3);
});

test("changing a password keeps the form and its error until the server accepts it", async () => {
  // The first request asks for the song sources.
  const request = jest.fn().mockResolvedValueOnce({}).mockRejectedValueOnce(new Error("That isn't your current password.")).mockResolvedValue({ ok: true });
  const notify = jest.fn();
  const props = { client: { request, read: () => undefined, user: session.user, server: session.server }, notify, player: {}, downloads: [], offline: false } as unknown as ScreenProps;
  render(<Account {...props} />);
  fireEvent.press(screen.getByText("Change password"));
  const values = { current: "old password", password: "a new password", confirm: "a new password" };
  fireEvent.changeText(screen.getByLabelText("Current password"), values.current);
  fireEvent.changeText(screen.getByLabelText("New password"), values.password);
  fireEvent.changeText(screen.getByLabelText("Confirm new password"), values.confirm);
  await fireEventAsync.press(screen.getByText("Save password"));
  expect(screen.getByText("That isn't your current password.")).toBeTruthy();
  expect(notify).not.toHaveBeenCalled();
  await fireEventAsync.press(screen.getByText("Save password"));
  expect(request).toHaveBeenLastCalledWith("/api/browser-auth/password", "POST", values);
  expect(notify).toHaveBeenCalledWith("Password changed");
  expect(screen.queryByLabelText("Current password")).toBeNull();
});

test("deleting the account leaves without another question, and only once the server did it", async () => {
  // The first request asks for the song sources.
  const request = jest.fn().mockResolvedValueOnce({}).mockRejectedValueOnce(new Error("That isn't your current password.")).mockResolvedValue({ ok: true });
  const logout = jest.fn();
  const props = { client: { request, read: () => undefined, user: session.user, server: session.server }, logout, notify: jest.fn(), player: {}, downloads: [], offline: false } as unknown as ScreenProps;
  render(<Account {...props} />);
  fireEvent.press(screen.getByText("Delete account"));
  fireEvent.changeText(screen.getByLabelText("Current password"), "a password");
  await fireEventAsync.press(screen.getByText("Delete for good"));
  expect(screen.getByText("That isn't your current password.")).toBeTruthy();
  expect(logout).not.toHaveBeenCalled();
  await fireEventAsync.press(screen.getByText("Delete for good"));
  expect(request).toHaveBeenLastCalledWith("/api/browser-auth/delete-account", "POST", { current: "a password" });
  expect(logout).toHaveBeenCalledWith(true);
});

test("a newer app on the server is offered until it is closed, and never offline", async () => {
  const os = Platform.OS;
  Platform.OS = "android";
  process.env.EXPO_PUBLIC_MINT_BUILD = "100";
  try {
    const kept = new Map<string, unknown>();
    const client = { server: "https://music.example", read: (key: string) => kept.get(key), write: (key: string, value: unknown) => { kept.set(key, value); },
      request: jest.fn(async () => ({ android: { version: "1.0.0", build: 101, bytes: 1 } })) } as unknown as ScreenProps["client"];
    const open = jest.spyOn(Linking, "openURL").mockResolvedValue(true);
    const view = render(<UpdateCard client={client} offline={false} notify={jest.fn()} />);
    fireEvent.press(await screen.findByText("Update Mint"));
    expect(open).toHaveBeenCalledWith("https://music.example/api/app/android");
    view.rerender(<UpdateCard client={client} offline notify={jest.fn()} />);
    expect(screen.queryByText("Update Mint")).toBeNull();
    view.rerender(<UpdateCard client={client} offline={false} notify={jest.fn()} />);
    fireEvent.press(screen.getByLabelText("Not now"));
    expect(screen.queryByText("Update Mint")).toBeNull();
    expect(kept.get("updateClosed")).toBe(101);
  } finally { Platform.OS = os; delete process.env.EXPO_PUBLIC_MINT_BUILD; }
});

test("signing out everywhere else asks first and works with no devices listed", async () => {
  const request = jest.fn(async (path: string) => path === "/api/devices" ? [] : { ok: true });
  const notify = jest.fn();
  const alert = jest.spyOn(Alert, "alert").mockImplementation(() => {});
  render(<Devices {...{ client: { request }, notify, offline: false, player: {} } as unknown as ScreenProps} />);
  await fireEventAsync.press(await screen.findByText("Sign out everywhere else"));
  expect(request).not.toHaveBeenCalledWith("/api/browser-auth/sign-out-others", "POST", {});
  await act(async () => { alert.mock.calls[0]![2]!.find(button => button.style === "destructive")!.onPress!(); });
  expect(request).toHaveBeenCalledWith("/api/browser-auth/sign-out-others", "POST", {});
  expect(notify).toHaveBeenCalledWith("Signed out everywhere else");
  alert.mockRestore();
  screen.unmount();
});

test("devices are asked for again only while their page is in front", async () => {
  const request = jest.fn(async () => []);
  const page = <Devices {...{ client: { request }, notify: jest.fn(), offline: false, player: {} } as unknown as ScreenProps} />;
  const asked = () => request.mock.calls.filter(([path]: unknown[]) => path === "/api/devices").length;
  jest.useFakeTimers();
  try {
    render(page);
    await act(async () => { await jest.advanceTimersByTimeAsync(5100); });
    expect(asked()).toBe(2);
    jest.mocked(useIsFocused).mockReturnValue(false);
    screen.rerender(React.cloneElement(page));
    await act(async () => { await jest.advanceTimersByTimeAsync(20000); });
    expect(asked()).toBe(3);
  } finally { screen.unmount(); jest.mocked(useIsFocused).mockReturnValue(true); jest.useRealTimers(); }
});

test("another music app gets a password only where the server allows it", async () => {
  const none = { enabled: true, username: "ada@example.invalid", password: null, apps: [] };
  const request = jest.fn(async (path: string, method?: string) => path === "/api/devices" ? []
    : method === "POST" ? { ...none, password: "fixture-password", apps: [{ id: "a", name: "Car", lastUsedAt: null }] } : none);
  const props = { client: { request, server: "https://mint.example" }, notify: jest.fn(), offline: false, player: {} } as unknown as ScreenProps;
  render(<Devices {...props} />);
  await fireEventAsync.press(await screen.findByText("Connect an app"));
  fireEvent.changeText(screen.getByLabelText("App name"), " Car ");
  await fireEventAsync.press(screen.getByText("Make password"));
  expect(request).toHaveBeenCalledWith("/api/music/other-apps", "POST", { name: "Car" });
  for (const text of ["https://mint.example", "ada@example.invalid", "fixture-password", "Car"]) expect(screen.getByText(text)).toBeTruthy();
  screen.rerender(<Devices {...props} offline />);
  screen.rerender(<Devices {...props} />);
  await screen.findByText("Connect an app");
  await waitFor(() => expect(screen.queryByText("Car")).toBeNull());
  expect(screen.getByText("fixture-password")).toBeTruthy();
  screen.unmount();
  render(<Devices {...{ client: { request: async (path: string) => path === "/api/devices" ? [] : { ...none, enabled: false } }, notify: jest.fn(), offline: false, player: {} } as unknown as ScreenProps} />);
  await screen.findByText("No other devices yet. Open Mint on one and it shows up here.");
  expect(screen.queryByText("Other music apps")).toBeNull();
  screen.unmount();
});

test("the offline Search tab plays only matching downloads without querying providers", () => {
  const request = jest.fn(), play = jest.fn();
  const props = {
    route: { kind: "search" }, offline: true, client: { request, url: () => "" },
    lists: keptLists({} as ScreenProps["client"]),
    downloads: [song, { ...song, id: "other", title: "Other" }], player: { play }, liked: new Set(),
  } as unknown as ScreenProps;
  render(<Discover {...props} />);
  fireEvent.changeText(screen.getByLabelText("Find a downloaded song"), "test");
  expect(screen.queryByText("Other")).toBeNull();
  fireEvent.press(screen.getByText(song.title));
  expect(play).toHaveBeenCalledWith([song], 0);
  expect(request).not.toHaveBeenCalled();
});

test("Downloads shows the space used and asks before removing everything", async () => {
  const removeDownloads = jest.fn(async () => {}), notify = jest.fn();
  const alert = jest.spyOn(Alert, "alert").mockImplementation(() => {});
  const client = { url: () => "", read: () => undefined } as unknown as ScreenProps["client"];
  const props = { route: { kind: "downloads" }, client, lists: keptLists(client), downloads: [song], downloadSize: async () => 312.4e6,
    removeDownloads, notify, player: {}, liked: new Set() } as unknown as ScreenProps;
  render(<Downloads {...props} />);
  expect(await screen.findByText("1 song · 313 MB")).toBeTruthy();
  fireEvent.press(screen.getByLabelText("Remove all downloads"));
  expect(removeDownloads).not.toHaveBeenCalled();
  await act(async () => { alert.mock.calls[0]![2]!.find(button => button.style === "destructive")!.onPress!(); });
  expect(removeDownloads).toHaveBeenCalledTimes(1);
  expect(notify).toHaveBeenCalledWith("Downloads removed");
  fireEvent(screen.getByLabelText("Download on Wi-Fi only"), "valueChange", false);
  expect(screen.getByLabelText("Download on Wi-Fi only").props.value).toBe(false);
  // Nothing saved by itself yet, so turning it off again needs no question.
  for (const on of [true, false]) {
    await act(async () => { fireEvent(screen.getByLabelText("Keep music ready offline"), "valueChange", on); });
    expect(screen.getByLabelText("Keep music ready offline").props.value).toBe(on);
  }
  expect(alert).toHaveBeenCalledTimes(1);
  alert.mockRestore();
});

test("offline Home leads with downloaded lists, artists and songs, and unsaved songs are dimmed", async () => {
  const go = jest.fn(), play = jest.fn(), downloads = [song, { ...song, id: "other", title: "Other", artist: "Sol" }];
  const client = { request: async () => ({ items: [], rows: [], next: null, total: 0 }), url: (path?: string) => path ?? "", read: () => undefined } as unknown as ScreenProps["client"];
  const lists = keptLists(client, downloads);
  lists.keep({ kind: "album", id: "record", title: "Record" });
  const props = { route: { kind: "home" }, offline: true, client, lists, downloads, player: { play }, go, liked: new Set() } as unknown as ScreenProps;
  const view = render(<Discover {...props} />);
  fireEvent.press(screen.getByLabelText("Record"));
  expect(go).toHaveBeenLastCalledWith({ kind: "album", id: "record", title: "Record" });
  fireEvent.press(screen.getByLabelText("Sol"));
  const artist = { kind: "downloads" as const, id: "Sol", title: "Sol" };
  expect(go).toHaveBeenLastCalledWith(artist);
  view.rerender(<Discover {...props} route={artist} />);
  expect(screen.queryByText(song.title)).toBeNull();
  fireEvent.press(screen.getByText("Play · 1"));
  expect(play).toHaveBeenCalledWith([downloads[1]]);
  view.unmount();
  render(<TrackRow screen={{ ...props, downloads: [song] }} track={downloads[1]} onPress={() => {}} />);
  expect(screen.getByLabelText("Other, Sol").props.accessibilityHint).toBe("Not downloaded");
  await act(async () => {});
});

test("each artist of a song opens their own page, and the rest of the row still plays it", async () => {
  const go = jest.fn(), onPress = jest.fn();
  const client = { request: async () => ({}), url: (path?: string) => path ?? "", read: () => undefined } as unknown as ScreenProps["client"];
  const props = { route: { kind: "home" }, client, downloads: [], player: {}, go, liked: new Set() } as unknown as ScreenProps;
  render(<TrackRow screen={props} track={{ ...song, title: "Duet", artist: "Sol, Luna" }} onPress={onPress} />);
  fireEvent.press(screen.getByText("Luna"));
  expect(go).toHaveBeenCalledWith({ kind: "artist", id: expect.stringMatching(/^ar_/), title: "Luna" });
  expect(onPress).not.toHaveBeenCalled();
  fireEvent.press(screen.getByText("Duet"));
  expect(onPress).toHaveBeenCalledTimes(1);
  await act(async () => {});
});

test("typing on drops the outdated search and looks the final one up twice, not per section", async () => {
  jest.useFakeTimers();
  try {
    const calls: { url: URL; signal: AbortSignal }[] = [];
    const request = jest.fn((path: string, _method: string, _body: unknown, signal: AbortSignal) => {
      calls.push({ url: new URL(path, session.server), signal });
      return new Promise(() => {});
    });
    const props = {
      route: { kind: "search" }, offline: false, client: { request, url: () => "", read: () => undefined, write: jest.fn() },
      downloads: [], player: {}, liked: new Set(),
    } as unknown as ScreenProps;
    render(<Discover {...props} />);
    const field = screen.getByLabelText("Search music");
    fireEvent.changeText(field, "da");
    act(() => { jest.advanceTimersByTime(200); });
    const library = calls.filter(call => call.url.pathname === "/api/player/catalog");
    expect(library).toHaveLength(3);
    fireEvent.changeText(field, "daft");
    expect(library.every(call => call.signal.aborted)).toBe(true);
    act(() => { jest.advanceTimersByTime(400); });
    const catalog = calls.filter(call => call.url.pathname === "/api/music/catalog/search");
    expect(catalog.map(call => [call.url.searchParams.get("q"), call.url.searchParams.get("kind")]))
      .toEqual([["daft", "song"], ["daft", "mixed"]]);
  } finally {
    jest.useRealTimers();
  }
});

test("a tapped suggestion or better spelling becomes the search", async () => {
  const request = jest.fn(async (path: string) => path.startsWith("/api/music/catalog/search")
    ? { results: [], corrected: path.includes("gardn") ? "garden lights" : undefined } : { items: [], total: 0, start: 0 });
  const props = {
    route: { kind: "search" }, offline: false,
    client: { request, url: () => "", read: (key: string) => key === "search:recent" ? ["gardn lights"] : undefined, write: jest.fn() },
    downloads: [], player: {}, liked: new Set(),
  } as unknown as ScreenProps;
  render(<Discover {...props} />);
  const field = screen.getByLabelText("Search music");
  fireEvent.changeText(field, "gar");
  fireEvent.press(screen.getByText("gardn lights"));
  expect(field.props.value).toBe("gardn lights");
  fireEvent.press(await screen.findByText(/Did you mean/));
  expect(field.props.value).toBe("garden lights");
  expect(await screen.findByText("No matches")).toBeTruthy();
  expect(screen.queryByText(/Did you mean/)).toBeNull();
});

test("a filter scrolls on through its whole list, and what was opened is kept", async () => {
  const id = (n: number) => `UC${String(n).padStart(22, "0")}`;
  const request = jest.fn(async (path: string) => {
    const url = new URL(path, session.server), last = url.searchParams.get("page") === "more";
    if (url.pathname.endsWith("/collections")) return { collections: [{ id: "p", title: "Daft nights", artworkUrl: null, artworkUrls: ["/a"] }] };
    if (url.pathname.endsWith("/lyrics/search")) return { songs: [{ item: { ...song, type: "track" }, line: "One more time", positionMs: 9000 }] };
    if (url.searchParams.get("kind") !== "artist") return { results: [], items: [] };
    return { results: [{ title: last ? "Late" : "Early", provider_id: id(last ? 2 : 1) }], next: last ? undefined : "more" };
  });
  const saved: Record<string, unknown> = {}, go = jest.fn(), play = jest.fn();
  const props = {
    route: { kind: "search" }, offline: false, client: { request, url: () => "", read: (key: string) => saved[key], write: (key: string, value: unknown) => { saved[key] = value; } },
    downloads: [], player: { play }, liked: new Set(), go,
  } as unknown as ScreenProps;
  render(<Discover {...props} />);
  const field = screen.getByLabelText("Search music");
  fireEvent.changeText(field, "daft");
  fireEvent.press(screen.getByText("Artists"));
  await screen.findByText("Early");
  await act(async () => { screen.UNSAFE_getByType(FlatList).props.onEndReached(); });
  fireEvent.press(screen.getByText("Late"));
  expect(go).toHaveBeenLastCalledWith({ kind: "artist", id: id(2), title: "Late" });
  fireEvent.press(screen.getByText("Playlists"));
  fireEvent.press(await screen.findByText("Daft nights"));
  fireEvent.changeText(field, "one more time");
  fireEvent.press(screen.getByText("Songs"));
  fireEvent.press(await screen.findByText("“One more time”"));
  expect(play).toHaveBeenLastCalledWith([expect.objectContaining({ id: song.id })], 0, 9);
  fireEvent.changeText(field, "");
  fireEvent.press(screen.getByLabelText("Late, Artist"));
  expect(go).toHaveBeenLastCalledWith({ kind: "artist", id: id(2), title: "Late" });
  expect((saved["search:picks"] as { title: string }[]).map(pick => pick.title)).toEqual(["Late", song.title, "Daft nights"]);
  expect(saved["search:recent"]).toEqual(["one more time", "daft"]);
  fireEvent.press(screen.getByLabelText("Remove Daft nights from recent searches"));
  expect(screen.queryByText("Daft nights")).toBeNull();
});

test("credits come after the lyrics, and a name opens a search", async () => {
  const go = jest.fn();
  const client = { request: async (path: string) => path.includes("/credits/") ? { credits: [{ role: "Written by", names: ["Ada", "Sol"] }] } : { lyrics: null, offsetMs: 0 }, url: () => "" };
  render(<LyricsView client={client as unknown as ScreenProps["client"]} go={go} p={{ current: song, queue: [song], index: 0, position: 0, duration: 1 } as unknown as React.ComponentProps<typeof LyricsView>["p"]} />);
  fireEvent.press(await screen.findByText("Sol"));
  expect(go).toHaveBeenCalledWith({ kind: "search", id: "Sol", title: "Search" });
});

test("cached metadata works offline but does not override revoked membership", async () => {
  const expire = jest.fn();
  const account = connect(session, expire);
  global.fetch = jest.fn().mockResolvedValueOnce({ ok: true, status: 200, json: async () => ({ songs: [song] }) })
    .mockResolvedValueOnce({ ok: false, status: 401, json: async () => ({ error: "Sign in again" }) });
  const path = "/api/music/recap";
  await account.client.request(path);
  account.setOffline(true);
  expect(await account.client.request(path)).toEqual({ songs: [song] });
  account.setOffline(false);
  await expect(account.client.request(path)).rejects.toThrow("Sign in again");
  expect(expire).toHaveBeenCalledTimes(1);
});

test("the active song stays available when navigating from Home to Library", async () => {
  const player = {
    current: song, playing: false, position: 0, duration: 20, queue: [song], index: 0,
    play: jest.fn(), toggle: jest.fn(), next: jest.fn(), previous: jest.fn(), seek: jest.fn(), enqueue: jest.fn(),
  };
  const account = connect(session, jest.fn());
  const client = { ...account.client, request: jest.fn().mockResolvedValue({
    shelves: [], quickPicks: [], collections: [], invitations: [], folders: [], artists: [], items: [], total: 0,
  }) };
  render(<SafeAreaProvider><Navigation screen={{
    player, client, offline: false, notify: jest.fn(), logout: jest.fn(), like: jest.fn(), liked: new Set(),
    download: jest.fn(), remove: jest.fn(), downloads: [], downloadSize: async () => 0, removeDownloads: jest.fn(), lists: keptLists(client),
  }} /></SafeAreaProvider>);
  await fireEventAsync.press(await screen.findByText("Your Library"));
  await screen.findByText("Downloads");
  fireEvent.press(screen.getByLabelText("Play"));
  expect(player.toggle).toHaveBeenCalledTimes(1);
  await fireEventAsync.press(screen.getByText("Downloads"));
  expect(await screen.findByText(/hold a song/)).toBeTruthy();
  await fireEventAsync.press(screen.getByLabelText("Expand player"));
  expect(await screen.findByText("Now Playing")).toBeTruthy();
});

test("links open their page in the app, a shared song in its album, and pages share their own link", async () => {
  const shared = { ...song, id: "10000000-0000-4000-8000-000000000002", title: "Second", album: "Record", albumId: "al_record" };
  const request = jest.fn(async (path: string) => path === "/api/player/items" ? { items: [shared] }
    : path.includes("kind=album") ? { title: "Record", items: [{ ...shared, id: song.id, title: "First" }, shared], total: 2, start: 0 }
      : path.includes("album-link") ? { browseId: null } : path === "/api/music/stations" ? { stations: [] }
        : { shelves: [], quickPicks: [], collections: [], invitations: [], folders: [], artists: [], albums: [], items: [], total: 0 });
  const client = { ...connect(session, jest.fn()).client, request }, notify = jest.fn();
  const player = { playing: false, position: 0, duration: 0, queue: [], index: 0, play: jest.fn() };
  // Arrived before anyone was signed in.
  openLink({ url: `mint://music.example.com/app/song/${shared.id}` });
  render(<SafeAreaProvider><Navigation screen={{
    player, client, offline: false, notify, logout: jest.fn(), like: jest.fn(), liked: new Set(),
    download: jest.fn(), remove: jest.fn(), downloads: [], downloadSize: async () => 0, removeDownloads: jest.fn(), lists: keptLists(client as never),
  } as never} /></SafeAreaProvider>);
  expect(await screen.findByText("Second")).toBeTruthy();
  expect(request).toHaveBeenCalledWith("/api/player/items", "POST", { ids: [shared.id] });
  await act(async () => openLink({ url: "mint://other.example.com/app/album/MPREx" }));
  expect(notify).toHaveBeenLastCalledWith("That link is for another Mint: other.example.com");
  await act(async () => openLink({ url: "mint://music.example.com/app/library/albums/al_record?type=track" }));
  const share = jest.spyOn(Share, "share").mockResolvedValue({ action: "sharedAction" });
  await fireEventAsync.press(await screen.findByLabelText("Share Record"));
  expect(share).toHaveBeenLastCalledWith({ message: "Record\nhttps://music.example.com/app/library/albums/al_record?type=track" });
});

/** A playlist of three songs, two to a page. */
function playlist(request: (path: string, method?: string, body?: unknown) => unknown) {
  const play = jest.fn(), notify = jest.fn();
  const props = {
    route: { kind: "playlist", id: "list" }, offline: false, downloads: [], liked: new Set(), notify, player: { play },
    client: { request: jest.fn(async (path: string, method?: string, body?: unknown) => request(path, method, body)), url: () => "", read: () => undefined },
  } as unknown as ScreenProps;
  props.lists = keptLists(props.client, props.downloads);
  return { play, notify, props };
}
function playlistPage(path: string) {
  const page = Number(path.split("page=")[1]);
  const entry = (n: number) => ({ entryId: `e${n}`, track: { ...song, id: `s${n}`, title: `Song ${n}`, stage: "ready", durationSec: 60, artworkUrl: "" } });
  return { id: "list", title: "Mix", role: "owner", rules: null, revision: 1, entryTotal: 3, durationTotal: 180, ownerName: "Listener",
    members: [], collaborators: [], entries: page ? [entry(3)] : [entry(1), entry(2)], hasMore: !page };
}
const show = (children: React.ReactNode) => render(<SafeAreaProvider><NavigationContainer><SheetHost>{children}</SheetHost></NavigationContainer></SafeAreaProvider>);
/** Opens the menu of something by its name. */
const dots = async (title: string) => fireEventAsync.press(await screen.findByLabelText(`More options for ${title}`));
const pick = async (label: string) => { await dots("Mix"); await fireEventAsync.press(screen.getByLabelText(label)); };
const rest = async (play: jest.Mock) => (await play.mock.calls[0][4])?.map((track: { id: string }) => track.id);
const played = (play: jest.Mock) => play.mock.calls[0][0].map((track: { id: string }) => track.id);

test("Play and Shuffle use songs that had not loaded yet", async () => {
  const { play, props } = playlist(playlistPage);
  show(<Songs {...props} />);
  await screen.findByText("Song 1");
  expect(screen.queryByText("Song 3")).toBeNull();
  await fireEventAsync.press(screen.getByLabelText("Play"));
  // It starts with what is there; the rest follows.
  expect(played(play)).toEqual(["s1", "s2"]);
  expect(await rest(play)).toEqual(["s1", "s2", "s3"]);
  play.mockClear();
  await fireEventAsync.press(screen.getByLabelText("Shuffle"));
  expect(played(play).sort()).toEqual(["s1", "s2", "s3"]);
});

test("a song tapped before the list has loaded plays on into the rest", async () => {
  const { play, props } = playlist(playlistPage);
  show(<Songs {...props} />);
  await fireEventAsync.press(await screen.findByText("Song 2"));
  expect(played(play)).toEqual(["s1", "s2"]);
  expect(play.mock.calls[0][1]).toBe(1);
  expect(await rest(play)).toEqual(["s1", "s2", "s3"]);
});

test("Play uses the loaded songs and says so when the rest can't load", async () => {
  const { play, notify, props } = playlist(path => {
    if (path.endsWith("page=1")) throw new Error("No connection");
    return playlistPage(path);
  });
  show(<Songs {...props} />);
  await screen.findByText("Song 1");
  await fireEventAsync.press(screen.getByLabelText("Play"));
  expect(played(play)).toEqual(["s1", "s2"]);
  expect(await rest(play)).toBeUndefined();
  expect(notify).toHaveBeenCalledWith(expect.stringContaining("first 2 songs"));
});

test("a refresh while Play waits still plays the whole list", async () => {
  const held: (() => void)[] = [];
  let hold = true;
  const { play, notify, props } = playlist(path => path.endsWith("page=1") && hold
    ? new Promise(done => held.push(() => done(playlistPage(path)))) : playlistPage(path));
  show(<Songs {...props} />);
  await screen.findByText("Song 1");
  fireEvent.press(screen.getByLabelText("Play"));
  await waitFor(() => expect(held).toHaveLength(1));
  hold = false;
  await act(async () => { screen.UNSAFE_getByType(FlatList).props.onRefresh(); });
  await act(async () => { held[0](); });
  expect(await rest(play)).toEqual(["s1", "s2", "s3"]);
  expect(notify).not.toHaveBeenCalled();
});

test("a playlist shared for listening plays but offers no changes", async () => {
  const { props } = playlist(path => ({ ...playlistPage(path), role: "viewer", members: [{ userId: "u", name: "Ada", canEdit: false }] }));
  show(<Songs {...props} />);
  await screen.findByText("Song 1");
  await dots("Mix");
  for (const label of ["Add songs", "Reorder songs", "Edit details", "Share", "Make private"]) expect(screen.queryByText(label)).toBeNull();
  expect(screen.getByText("Leave playlist")).toBeTruthy();
  await fireEventAsync.press(screen.getByText("People"));
  expect(screen.getByText("Can listen")).toBeTruthy();
});

test("an owner turns a playlist's link on", async () => {
  let share: object | null = null;
  const sent: unknown[] = [];
  const { props } = playlist((path, method, body) => {
    if (method === "PATCH") { sent.push(body); share = { code: "ABCDEFGH2345", canEdit: false }; return { id: "list", revision: 2 }; }
    return { ...playlistPage(path), share };
  });
  show(<Songs {...props} />);
  await pick("Share");
  expect(screen.queryByText("Send link")).toBeNull();
  await fireEventAsync.press(screen.getByText("Can listen"));
  expect(sent).toEqual([{ action: "share", access: "listen", revision: 1 }]);
  expect(await screen.findByText("Send link")).toBeTruthy();
});

test("an owner invites people to a playlist by name or email", async () => {
  const sent: unknown[] = [], collaborators: object[] = [];
  const { props } = playlist((path, method, body) => {
    if (method === "PATCH") { sent.push(body); collaborators.push({ userId: "u", name: "Ada", accepted: false, canEdit: true }); return {}; }
    return { ...playlistPage(path), revision: 1 + sent.length, collaborators: [...collaborators] };
  });
  const search = jest.fn(async () => ({ ok: true, json: async () => ({ users: [{ id: "u", name: "Ada" }] }) }));
  const store = { subscribe: () => () => {}, get: () => null };
  show(<PeopleContext.Provider value={{ client: { ...props.client, fetch: search }, store } as never}><Songs {...props} /></PeopleContext.Provider>);
  await pick("Share");
  fireEvent.changeText(screen.getByLabelText("Invite by name or email"), "ada");
  await fireEventAsync.press(await screen.findByLabelText("Invite Ada"));
  expect(await screen.findByText("Already in")).toBeTruthy();
  search.mockClear();
  fireEvent.changeText(screen.getByLabelText("Invite by name or email"), "sam@example.com");
  await fireEventAsync.press(screen.getByText("Invite by email"));
  expect(sent).toEqual([{ action: "invite", revision: 1, userId: "u" }, { action: "invite", revision: 2, email: "sam@example.com" }]);
  expect(search).not.toHaveBeenCalled();
});

test("the whole queue is kept as a playlist, and a failure can be tried again", async () => {
  const id = (n: number) => `00000000-0000-4000-8000-00000000000${n}`;
  const queue = [1, 2, 3].map(n => ({ ...song, id: id(n), order: n }));
  const notify = jest.fn();
  const request = jest.fn().mockRejectedValueOnce(new Error("No connection")).mockResolvedValue({ id: "p", revision: 1 });
  render(<Queue p={{ queue, index: 1, current: queue[1] } as never} client={{ url: () => undefined, request } as never} notify={notify} />);
  await fireEventAsync.press(screen.getByText("Save as playlist"));
  expect(notify).toHaveBeenLastCalledWith("No connection");
  await fireEventAsync.press(screen.getByText("Save as playlist"));
  expect(request).toHaveBeenLastCalledWith("/api/music/collections", "POST", expect.objectContaining({ trackIds: queue.map(track => track.id) }));
  expect(screen.getByText("Saved")).toBeTruthy();
});

test("searching a playlist finds songs further down", async () => {
  const { props } = playlist(playlistPage);
  show(<Songs {...props} />);
  await screen.findByText("Song 1");
  fireEvent.changeText(screen.getByPlaceholderText("Search in Mix"), "song 3");
  expect(await screen.findByText("Song 3")).toBeTruthy();
});

test("Add songs finds library and other songs, adds each with one tap and lets a failed one be retried", async () => {
  const added: string[] = [];
  let refuse = true;
  const { props } = playlist((path, method, body) => {
    if (method === "PATCH") { added.push((body as { trackIds: string[] }).trackIds[0]); return {}; }
    if (path.includes("/library?")) return { tracks: [{ ...song, id: "own", title: "Echo", stage: "ready", durationSec: 60, artworkUrl: "" }], nextPage: null };
    if (path.includes("/catalog/search")) {
      const row = (title: string, id: string) => ({ title, artist: "Listener", provider_id: id, kind: "song", duration_seconds: 60, importable: true });
      return { results: [row("echo", "aaaaaaaaaaa"), row("Echo Two", "bbbbbbbbbbb"), row("Echo Three", "ccccccccccc")] };
    }
    return playlistPage(path);
  });
  const reply = (status: number, value: unknown) => ({ ok: status < 400, status, headers: new Headers({ "content-type": "application/json" }),
    json: async () => value, text: async () => JSON.stringify(value) });
  const fetcher = jest.fn(async (_path: string, init?: { body?: string }) => {
    const id = /[bc]{11}/.exec(`${_path}${init?.body ?? ""}`)?.[0];
    if (!id) return reply(200, { items: [], tracks: [] });
    if (id[0] === "c" && refuse) return reply(500, { error: "Try later" });
    return reply(200, { trackId: `10000000-0000-4000-8000-00000000000${id[0] === "b" ? 2 : 3}`, stage: "queued", needsQueue: false });
  });
  (props.client as unknown as { fetch: unknown }).fetch = fetcher;
  const view = show(<ImportProvider client={props.client} player={props.player} notify={props.notify}><Songs {...props} /></ImportProvider>);
  await pick("Add songs");
  fireEvent.changeText(screen.getByLabelText("Search for songs"), "echo");
  await screen.findByText("Echo Two");
  expect(screen.queryByText("echo")).toBeNull();
  fireEvent.press(screen.getByText("Echo"));
  fireEvent.press(screen.getByText("Echo Two"));
  await waitFor(() => expect(added).toEqual(["own", "10000000-0000-4000-8000-000000000002"]));
  await fireEventAsync.press(screen.getByText("Echo Three"));
  await screen.findByText("Couldn't add. Tap to try again.");
  refuse = false;
  await fireEventAsync.press(screen.getByText("Echo Three"));
  await waitFor(() => expect(added).toHaveLength(3));
  expect(await screen.findByLabelText("Add Echo Three by Listener again")).toBeTruthy();
  view.unmount();
});

test("Add songs keeps library results when the wider search fails", async () => {
  const { props } = playlist(path => {
    if (path.includes("/library?")) return { tracks: [{ ...song, id: "own", title: "Echo", stage: "ready", durationSec: 60, artworkUrl: "" }], nextPage: null };
    if (path.includes("/catalog/search")) throw new Error("No connection");
    return playlistPage(path);
  });
  const view = show(<ImportProvider client={props.client} player={props.player} notify={props.notify}><Songs {...props} /></ImportProvider>);
  await pick("Add songs");
  fireEvent.changeText(screen.getByLabelText("Search for songs"), "echo");
  expect(await screen.findByText("Some songs couldn't load.")).toBeTruthy();
  expect(screen.getByText("Echo")).toBeTruthy();
  expect(screen.queryByText("No songs found.")).toBeNull();
  view.unmount();
});

test("suggested artists and albums on Home open their pages", async () => {
  const artist = { kind: "ytArtist", id: "UCfixture", title: "Suggested artist" };
  const album = { kind: "ytAlbum", id: "MPREfixture", title: "Suggested album" };
  const home = { quickPicks: [], shelves: [
    { id: "more-like-UCfixture", kind: "artists", title: "More like", items: [artist] },
    { id: "new-from-UCfixture", kind: "cards", title: "New from", items: [album] },
  ] };
  const client = { url: () => undefined, read: () => undefined, write: jest.fn(),
    request: jest.fn(async (path: string) => path === "/api/music/home" ? home : { stations: [] }) };
  const go = jest.fn();
  const props = { route: { kind: "home" }, client, go, notify: jest.fn(), player: {}, liked: new Set(), downloads: [] } as unknown as ScreenProps;
  render(<SafeAreaProvider><Discover {...props} /></SafeAreaProvider>);
  fireEvent.press(await screen.findByLabelText(artist.title));
  expect(go).toHaveBeenLastCalledWith({ kind: "artist", id: artist.id, title: artist.title });
  fireEvent.press(await screen.findByLabelText(album.title));
  expect(go).toHaveBeenLastCalledWith({ kind: "album", id: album.id, title: album.title });
});

test("following an artist offers to add everything, once", async () => {
  const artist = { id: "UCfixture", name: "Fixture" };
  const request = jest.fn(async (_path: string, method = "GET") => method === "GET" ? { artists: [] } : { following: method === "PUT" });
  const notify = jest.fn();
  const props = { client: { request }, notify, offline: false } as unknown as ScreenProps;
  render(<FollowButton screen={props} artist={artist} />);
  await screen.findByText("Follow");
  expect(screen.queryByText("Add everything")).toBeNull();
  await fireEventAsync.press(screen.getByText("Follow"));
  await fireEventAsync.press(await screen.findByText("Add everything"));
  expect(request).toHaveBeenLastCalledWith("/api/music/artist-follows/UCfixture", "PUT", { name: "Fixture", thumbnailUrl: undefined, everything: true });
  expect(notify).toHaveBeenCalledWith(expect.stringContaining("Adding everything by Fixture"));
  expect(screen.queryByText("Add everything")).toBeNull();
  await fireEventAsync.press(screen.getByText("Following"));
  expect(await screen.findByText("Follow")).toBeTruthy();
});

test("See all on an artist lists every release, with one tap to only albums", async () => {
  const release = (id: string, album_type: string) => ({ provider_id: id, title: id, kind: "album", album_type, year: "2024" });
  const items = [release("MPREalbum", "album"), ...Array.from({ length: 10 }, (_, i) => release(`MPREsingle${i}`, "single"))];
  const request = jest.fn(async (path: string) => path.endsWith("/releases") ? { items: [...items, release("MPREdeep", "album")], complete: false }
    : path.includes("/artist/") ? { name: "Fixture", items } : { artists: [] });
  const go = jest.fn();
  const props = (route: object) => ({ route, go, offline: false, client: { request, url: () => undefined, read: () => undefined }, player: {}, liked: new Set(), downloads: [] }) as unknown as ScreenProps;
  const artist = render(<SafeAreaProvider><Discover {...props({ kind: "artist", id: "UCfixture" })} /></SafeAreaProvider>);
  fireEvent.press(await screen.findByLabelText("See all: Singles & EPs"));
  expect(go).toHaveBeenLastCalledWith({ kind: "savedAlbums", id: "UCfixture", title: "Fixture" });
  artist.unmount();
  render(<Discover {...props({ kind: "savedAlbums", id: "UCfixture", title: "Fixture" })} />);
  fireEvent.press(await screen.findByText("Albums"));
  expect(screen.queryByText("MPREsingle0")).toBeNull();
  expect(screen.getByText(/newest 12 releases/)).toBeTruthy();
  fireEvent.press(screen.getByText("MPREdeep"));
  expect(go).toHaveBeenLastCalledWith({ kind: "album", id: "MPREdeep", title: "MPREdeep" });
});

/** A small library whose writes are recorded, shown under a sheet host. */
function library(change: (path: string, method: string, body?: unknown) => unknown = () => ({})) {
  const sent: [string, string, unknown?][] = [];
  const data: Record<string, unknown> = {
    "/api/music/collections": { folders: [{ id: "f", title: "Gym" }], invitations: [], pins: [{ kind: "album", id: "MPREa" }],
      collections: [{ id: "list", title: "Mix", role: "owner", rules: null, pinned: false, folderId: "f", updatedAt: "2026-01-01T00:00:00Z" },
        { id: "other", title: "Loose", role: "owner", rules: null, pinned: false, folderId: null, updatedAt: "2026-01-01T00:00:00Z" }] },
    "/api/music/collections/list?page=0": { revision: 7 },
    "/api/music/albums": { albums: [{ id: "MPREa", title: "Blue", artist: "Listener", artworkUrl: null }] },
    "/api/music/artist-follows": { artists: [{ id: "UCa", name: "Abba", thumbnailUrl: null }] },
    "/api/blends": { blends: [{ id: "b", name: "Duo", memberCount: 2, trackCount: 3, artworkUrls: [], status: "active" }] },
  };
  const go = jest.fn(), notify = jest.fn();
  const client = { user: session.user, url: () => "", read: () => undefined, write: jest.fn(),
    request: jest.fn(async (path: string, method = "GET", body?: unknown) => {
      if (method === "GET") return data[path] ?? { stations: [] };
      sent.push([method, path, body]);
      return change(path, method, body);
    }) };
  const props = { route: { kind: "library" }, client, go, notify, player: {}, liked: new Set(), downloads: [], offline: false } as unknown as ScreenProps;
  props.lists = keptLists(props.client);
  show(<SheetHost><Discover {...props} /></SheetHost>);
  return { sent, go, notify };
}

test("the dots act on that item: pin, unpin, rename and remove", async () => {
  const { sent, go } = library();
  expect(await screen.findByLabelText(/^Pinned\. Blue/)).toBeTruthy();
  await dots("Mix");
  await fireEventAsync.press(screen.getByLabelText("Pin to top"));
  await dots("Blue");
  await fireEventAsync.press(screen.getByLabelText("Unpin"));
  await dots("Duo");
  await fireEventAsync.press(screen.getByLabelText("Pin to top"));
  await dots("Abba");
  await fireEventAsync.press(screen.getByLabelText("Unfollow"));
  await dots("Duo");
  await fireEventAsync.press(screen.getByLabelText("Rename"));
  fireEvent.changeText(screen.getByLabelText("Name"), " Night ");
  await fireEventAsync.press(screen.getByText("Save"));
  expect(sent).toEqual([
    ["PATCH", "/api/music/collections/list/organization", { pinned: true, folderId: "f" }],
    ["DELETE", "/api/music/pins/album/MPREa", undefined],
    ["PUT", "/api/music/pins/blend/b", undefined],
    ["DELETE", "/api/music/artist-follows/UCa", undefined],
    ["POST", "/api/blends/b/rename", { name: "Night" }],
  ]);
  expect(go).not.toHaveBeenCalled();
  await pick("Edit details");
  expect(go).toHaveBeenCalledWith({ kind: "playlist", id: "list", title: "Mix", page: "edit" });
});

test("a playlist has Play, Shuffle and one menu, and Enhance keeps what is added where it was shown", async () => {
  const sent: object[] = [], ids = ["s1", "s2", "s3"], patch = (body: { action: string; trackIds?: string[] }) => { sent.push(body); if (body.trackIds) ids.push(...body.trackIds); return {}; };
  const { props } = playlist((path, method, body) => method === "PATCH" ? patch(body as never)
    : !path.startsWith("/api/music/collections") ? { items: [{ track: { ...song, id: "new", title: "Fits well", stage: "ready", durationSec: 60 }, reason: "Like s1" }] }
    : { ...playlistPage(path), onProfile: true, entryTotal: ids.length, hasMore: false, entries: ids.map(id => ({ entryId: `e-${id}`, track: { ...song, id, title: id, stage: "ready", durationSec: 60, artworkUrl: "" } })) });
  const kept = new Map<string, unknown>();
  Object.assign(props.client, { read: (key: string) => kept.get(key), write: (key: string, value: unknown) => kept.set(key, value) });
  show(<Songs {...props} />);
  await screen.findByText("s1");
  for (const label of ["+ Songs", "Edit", "Share", "More"]) expect(screen.queryByText(label)).toBeNull();
  expect(screen.getByText(/^Public playlist · /)).toBeTruthy();
  await pick("Enhance");
  expect(await screen.findByText("Fits well")).toBeTruthy();
  await fireEventAsync.press(screen.getByLabelText("Add Fits well to this playlist"));
  await waitFor(() => expect(sent.length).toBeGreaterThan(1));
  expect(sent[0]).toMatchObject({ trackIds: ["new"] });
  expect(sent[1]).toMatchObject({ action: "reorder" });
  await pick("Turn off Enhance");
  expect(screen.queryByText("Enhance is on")).toBeNull();
});

test("a folder shows only its playlists, and a failed move stays open with the reason", async () => {
  const { sent } = library(path => { if (path.endsWith("/organization")) throw new Error("Folder not found."); return {}; });
  await fireEventAsync.press(await screen.findByText("Playlists"));
  fireEvent.press(screen.getByLabelText("Folder Gym"));
  expect(screen.queryByText("Loose")).toBeNull();
  await dots("Mix");
  await fireEventAsync.press(screen.getByLabelText("Move to folder"));
  await fireEventAsync.press(screen.getByLabelText("No folder"));
  expect(sent).toEqual([["PATCH", "/api/music/collections/list/organization", { pinned: false, folderId: null }]]);
  expect(await screen.findByText("Folder not found.")).toBeTruthy();
});

test("a Blend in the library opens as its own page, plays, and says why when it can't load", async () => {
  const { go } = library();
  await fireEventAsync.press(await screen.findByLabelText("Duo, Blend · 2 members"));
  const route = { kind: "blend", id: "b", title: "Duo" };
  expect(go).toHaveBeenCalledWith(route);
  screen.unmount();
  const tracks = ["member", "both"].map((source, i) => ({ trackId: `s${i}`, title: `Song ${i}`, artist: "Sol", artworkUrl: null, durationSec: 60, source, attributedTo: ["user"] }));
  const blend = { id: "b", name: "Duo", status: "active", memberCount: 2, trackCount: 2, artworkUrls: [], code: "ABC", isCreator: true, matchPercent: 72,
    members: [{ userId: "user", name: "Listener" }, { userId: "sam", name: "Sam" }], sharedArtists: [], memberTaste: [], tracks };
  let fail = true;
  const { play, props } = playlist(path => { if (fail) throw new Error("No connection"); return path === "/api/blends/b" ? blend : {}; });
  show(<SheetHost><Discover {...{ ...props, route, client: { ...props.client, user: session.user } } as ScreenProps} /></SheetHost>);
  expect(await screen.findByText("No connection")).toBeTruthy();
  fail = false;
  await fireEventAsync.press(screen.getByText("Try again"));
  expect(await screen.findByText("You and Sam")).toBeTruthy();
  expect(screen.getByText("Blend · 2 songs · 72% match")).toBeTruthy();
  await fireEventAsync.press(screen.getByLabelText("Play"));
  expect(played(play)).toEqual(["s0", "s1"]);
  fireEvent.press(screen.getByText("Shared"));
  await fireEventAsync.press(screen.getByLabelText("Play"));
  expect(play.mock.calls[1][0].map((track: { id: string }) => track.id)).toEqual(["s1"]);
});

test("Download on a playlist saves every page, also after the page is closed", async () => {
  const { props } = playlist(playlistPage);
  const view = show(<Songs {...props} />);
  await pick("Download");
  view.unmount();
  await waitFor(() => expect(props.downloads.map(track => track.id).sort()).toEqual(["s1", "s2", "s3"]));
  expect(props.lists.status({ kind: "playlist", id: "list" })).toEqual({ state: "saved", total: 3, saved: 3 });
});

test("a downloaded catalog album plays offline from its own page", async () => {
  const id = "MPREfixture", saved = { ...song, id: "t1", title: "One", videoId: "aaaaaaaaaaa" };
  const row = (title: string, video: string) => ({ title, artist: "Listener", provider_id: video, video_id: video, duration_seconds: 60, importable: true });
  const { play, notify, props } = playlist(path => path.includes("/album/")
    ? { title: "Record", artist: "Listener", complete: true, tracks: [row("One", "aaaaaaaaaaa"), row("Two", "bbbbbbbbbbb")] } : { albums: [] });
  Object.assign(props, { route: { kind: "album", id }, offline: true, downloads: [saved] });
  (props.client as unknown as { fetch: unknown }).fetch = jest.fn();
  const view = show(<ImportProvider client={props.client} player={props.player} notify={notify}><Discover {...props} /></ImportProvider>);
  await screen.findByText("Two");
  await fireEventAsync.press(screen.getByLabelText("Play"));
  expect(play).toHaveBeenCalledWith([saved]);
  await fireEventAsync.press(screen.getByText("One"));
  expect(play).toHaveBeenLastCalledWith([saved], 0);
  view.unmount();
});

test("an album offers its Versions only when some of its songs are in Mint, as on the web", async () => {
  const mine = { mayChoose: true, versions: true, server: { mode: "balanced", highest: "cd" }, sources: [{ id: "a", name: "A" }, { id: "b", name: "B" }] };
  const row = (library?: object) => ({ title: "One", artist: "Listener", provider_id: "aaaaaaaaaaa", video_id: "aaaaaaaaaaa", duration_seconds: 60, importable: true, library });
  for (const saved of [false, true]) {
    const { notify, props } = playlist(path => path === "/api/sources" ? mine : path.includes("/album/")
      ? { title: "Record", artist: "Listener", complete: true, tracks: [row(saved ? { trackId: "10000000-0000-4000-8000-000000000002", stage: "ready" } : undefined)] } : { albums: [] });
    Object.assign(props, { route: { kind: "album", id: "MPREb_fixture" } });
    const view = show(<SheetHost><ImportProvider client={props.client} player={props.player} notify={notify}><Discover {...props} /></ImportProvider></SheetHost>);
    await screen.findByText("One");
    await waitFor(() => expect(props.client.request).toHaveBeenCalledWith("/api/sources", "GET", undefined, undefined));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 50)); });
    expect(!!screen.queryByLabelText("More options for Record")).toBe(saved);
    if (saved) { fireEvent.press(screen.getByLabelText("More options for Record")); screen.getByLabelText("Versions"); }
    view.unmount();
  }
});

test("album songs that aren't in Mint yet are added, then downloaded", async () => {
  const id = "MPREb_fixture", track = "10000000-0000-4000-8000-000000000002";
  const reply = (value: unknown) => ({ ok: true, status: 200, headers: new Headers({ "content-type": "application/json" }), json: async () => value, text: async () => JSON.stringify(value) });
  const asked: string[] = [];
  const client = {
    request: async () => ({ title: "Record", artist: "Listener", complete: true,
      tracks: [{ title: "One", provider_id: "aaaaaaaaaaa", video_id: "aaaaaaaaaaa", duration_seconds: 60, importable: true }] }),
    fetch: async (path: string) => {
      asked.push(path);
      return reply(/album/.test(path) ? { albumId: id, tracks: [{ videoId: "aaaaaaaaaaa", trackId: track, stage: "ready", error: null }] }
        : { items: [{ id: track, title: "One", artist: "Listener", type: "track" }], total: 1, start: 0, size: 50 });
    },
  } as unknown as ScreenProps["client"];
  const [wanted] = await listSongs(client).songs({ kind: "album", id, title: "Record" });
  expect(wanted).toMatchObject({ videoId: "aaaaaaaaaaa" });
  expect(await wanted.add!()).toMatchObject({ id: track, title: "One" });
  expect(asked.length).toBeGreaterThan(1);
});

test("a song not in Mint yet can be liked and queued without playing it", async () => {
  const ids = { bbbbbbbbbbb: "10000000-0000-4000-8000-000000000002", ccccccccccc: "10000000-0000-4000-8000-000000000003" };
  const reply = (status: number, value: unknown) => ({ ok: status < 400, status, headers: new Headers({ "content-type": "application/json" }),
    json: async () => value, text: async () => JSON.stringify(value) });
  const fetcher = jest.fn(async (path: string, init?: { body?: string }) => {
    const body = JSON.parse(init?.body ?? "{}");
    if (path.endsWith("/player/items")) return reply(200, { items: body.ids.map((id: string) => ({ id, type: "track", title: id.endsWith("2") ? "One" : "Two", artist: "Listener" })) });
    if (body.videoId === "ddddddddddd") return reply(500, {});
    return reply(200, { trackId: ids[body.videoId as keyof typeof ids], stage: "ready", needsQueue: false });
  });
  const play = jest.fn(), enqueue = jest.fn(), like = jest.fn(), notify = jest.fn(), actions = jest.fn();
  const props = { route: { kind: "search" }, offline: false, downloads: [], liked: new Set(), notify, like, actions, player: { play, enqueue },
    client: { fetch: fetcher, url: () => "", read: () => undefined, request: () => new Promise(() => {}) } } as unknown as ScreenProps;
  const context = { query: "echo" };
  const list = [["One", "bbbbbbbbbbb"], ["Two", "ccccccccccc"], ["Three", "ddddddddddd"]]
    .map(([title, videoId]) => ({ title, artist: "Listener", videoId, context }));
  const tree = (screen: ScreenProps) => <ImportProvider client={props.client} player={props.player} notify={notify}><SongList screen={screen} songs={list} /></ImportProvider>;
  const view = show(tree(props));
  await fireEventAsync.press(screen.getByLabelText("Save One to Liked Songs"));
  expect(jest.requireMock("expo-haptics").impactAsync).toHaveBeenCalledTimes(1);
  await waitFor(() => expect(like).toHaveBeenCalledWith(expect.objectContaining({ id: ids.bbbbbbbbbbb, title: "One" }), true));
  await fireEventAsync.press(screen.getByLabelText("Save Three to Liked Songs"));
  await waitFor(() => expect(notify).toHaveBeenLastCalledWith(expect.stringContaining("Try again")));
  expect(like).toHaveBeenCalledTimes(1);
  expect(screen.getByLabelText("Save Three to Liked Songs")).toBeTruthy();

  fireEvent.press(screen.getByLabelText("More options for Two"));
  const [track, add] = actions.mock.calls[0];
  const menu = show(<Actions screen={props} track={track} add={add} remove={jest.fn()} close={jest.fn()} />);
  expect(menu.queryByText("Start radio")).toBeNull();
  await fireEventAsync.press(menu.getByText("Play next"));
  await waitFor(() => expect(enqueue).toHaveBeenCalledWith(expect.objectContaining({ id: ids.ccccccccccc }), true));
  expect(play).not.toHaveBeenCalled();
  menu.unmount();

  view.unmount();

  show(tree({ ...props, offline: true }));
  expect(screen.getByLabelText("More options for Three")).toBeDisabled();
});

test("pulling Home down keeps what is shown while it loads and when it fails", async () => {
  const home = (title: string) => ({ quickPicks: [], shelves: [{ id: "top-artists", kind: "artists", title: "Artists", items: [{ kind: "artist", id: "ar_one", title }] }] });
  let answer: { resolve(value: unknown): void; reject(error: Error): void };
  const request = jest.fn((path: string) => path === "/api/music/home" ? new Promise((resolve, reject) => { answer = { resolve, reject }; }) : Promise.resolve({ stations: [] }));
  const notify = jest.fn();
  const props = { route: { kind: "home" }, client: { url: () => undefined, read: () => undefined, write: jest.fn(), request }, go: jest.fn(), notify,
    player: {}, liked: new Set(), downloads: [] } as unknown as ScreenProps;
  render(<SafeAreaProvider><Discover {...props} /></SafeAreaProvider>);
  const pull = () => screen.UNSAFE_getByType(RefreshControl).props;
  expect(screen.getByLabelText("Loading your music")).toBeTruthy();
  await act(async () => answer.resolve(home("Before")));
  for (const fail of [true, false]) {
    await act(async () => pull().onRefresh());
    expect(pull().refreshing).toBe(true);
    expect(screen.getByLabelText("Before")).toBeTruthy();
    await act(async () => fail ? answer.reject(new Error("No connection")) : answer.resolve(home("After")));
    expect(pull().refreshing).toBe(false);
    expect(screen.getByLabelText(fail ? "Before" : "After")).toBeTruthy();
    expect(notify).toHaveBeenCalledTimes(1);
  }
});

test("an artist page leads with the newest release and lists singles apart from albums", async () => {
  const album = (title: string, year: string, album_type: string) => ({ kind: "album", title, year, album_type, provider_id: `MPRE${title}` });
  const artist = { name: "Listener", items: [album("Old", "2019", "album"), album("Newest", "2025", "single"), album("Short", "2021", "ep")] };
  const go = jest.fn();
  const props = { route: { kind: "artist", id: "UCfixture" }, go, notify: jest.fn(), player: {}, liked: new Set(), downloads: [],
    client: { url: () => undefined, read: () => undefined, request: jest.fn(async (path: string) => path.includes("/artist/") ? artist : { artists: [] }) } } as unknown as ScreenProps;
  show(<Discover {...props} />);
  fireEvent.press(await screen.findByLabelText("Latest release: Newest"));
  expect(go).toHaveBeenLastCalledWith({ kind: "album", id: "MPRENewest", title: "Newest" });
  expect(screen.getByText("Single · 2025")).toBeTruthy();
  for (const title of ["Albums", "Old", "Singles & EPs", "Short"]) expect(screen.getByText(title)).toBeTruthy();
});
