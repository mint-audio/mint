import React from "react";
import { act, fireEvent, fireEventAsync, render, screen } from "@testing-library/react-native";
import * as Secure from "expo-secure-store";
import * as FS from "expo-file-system/legacy";
import App from "../App";
import { connect, key, restore, signIn, type SavedSession } from "../src/services/client";
import { likeOutbox } from "../src/services/transport";
import type { Shared } from "../src/navigation/RootNavigator";

let mockShared: Shared;
jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Ionicons" }));
jest.mock("react-native-gesture-handler", () => ({ GestureHandlerRootView: "Root" }));
jest.mock("expo-linear-gradient", () => ({ LinearGradient: "Gradient" }));
jest.mock("expo-crypto", () => { let n = 0; return { randomUUID: () => `scope-${++n}` }; });
jest.mock("expo/fetch", () => ({ fetch: jest.fn() }));
jest.mock("@react-native-community/netinfo", () => ({ addEventListener: (listen: (state: object) => void) => {
  listen({ isConnected: true, type: "wifi" });
  return () => {};
} }));
jest.mock("react-native-safe-area-context", () => require("react-native-safe-area-context/jest/mock").default);
jest.mock("../src/ui/primitives", () => {
  const { Text } = require("react-native");
  return { Art: "Art", Button: ({ label, onPress }: { label: string; onPress(): void }) => <Text onPress={onPress}>{label}</Text> };
});
jest.mock("../src/services/health", () => ({
  health: { connect: () => () => {}, error() {} }, CrashScreen: ({ children }: { children: React.ReactNode }) => children,
}));
jest.mock("../src/features/player/remote", () => ({ remote: { onLike: () => () => {}, setLiked() {}, clearWidget: jest.fn() } }));
jest.mock("../src/features/discover/useSlideSong", () => ({ useSlideSong() {} }));
jest.mock("../src/features/player/usePlayer", () => ({ usePlayer: () => ({}) }));
jest.mock("../src/features/settings/sync", () => ({ useDeviceSync() {} }));
jest.mock("../src/features/devices/playback", () => ({ useDevicePlayback: ({ player }: { player: object }) => ({ player }) }));
jest.mock("../src/features/social/jam", () => ({ SocialProvider: ({ children }: { children: React.ReactNode }) => children }));
jest.mock("../src/features/catalog/imports", () => ({ ImportProvider: ({ children }: { children: React.ReactNode }) => children }));
jest.mock("../src/navigation/RootNavigator", () => {
  const { Text } = require("react-native");
  return { __esModule: true, default: ({ screen: shared }: { screen: Shared }) => {
    mockShared = shared;
    return <Text>{`${shared.offline ? "Offline" : "Signed in"} with ${shared.downloads.map(t => t.title).join()}`}</Text>;
  } };
});
jest.mock("expo-secure-store", () => {
  let data: string | null = null;
  return {
    setItemAsync: jest.fn(async (_key: string, value: string) => { data = value; }),
    getItemAsync: async () => data,
    deleteItemAsync: async () => { data = null; },
  };
});
jest.mock("expo-sqlite", () => ({
  openDatabaseSync() {
    const records = new Map<string, { value: string }>();
    return {
      execSync() {},
      getFirstSync: (_sql: string, scope: string, name: string) => records.get(`${scope}:${name}`),
      runSync(sql: string, scope: string, name?: string, value?: string, at?: number, used?: number) {
        if (!sql.startsWith("DELETE")) records.set(`${scope}:${name}`, { value: value!, at, used } as { value: string });
        else for (const id of [...records.keys()]) if (name ? id === `${scope}:${name}` : id.startsWith(`${scope}:`)) records.delete(id);
      },
    };
  },
}));
jest.mock("expo-file-system", () => ({ Directory: class { exists = false; }, File: class {}, Paths: { cache: "file:///cache/" } }));
jest.mock("expo-file-system/legacy", () => {
  const files = new Set<string>();
  return {
    documentDirectory: "file:///device/", files,
    makeDirectoryAsync: async () => {}, getFreeDiskStorageAsync: async () => 1e10,
    moveAsync: async ({ from, to }: { from: string; to: string }) => { files.delete(from); files.add(to); },
    deleteAsync: async (path: string) => { for (const file of [...files]) if (file.startsWith(path)) files.delete(file); },
    downloadAsync: jest.fn(async (_uri: string, to: string) => { files.add(to); return { status: 200, headers: { "content-type": "audio/mpeg" } }; }),
    getInfoAsync: async (path: string) => ({ exists: files.has(path), size: 4096 }),
  };
});

const server = "https://music.example.com";
const song = { title: "Test recording", artist: "Listener", id: "10000000-0000-4000-8000-000000000001" };
const files = (FS as unknown as { files: Set<string> }).files;
const original = global.fetch;

const answer = (status: number, body: unknown) => ({ ok: status < 400, status, json: async () => body });
const login = (id: string) => answer(200, { user: { id, name: id, email: `${id}@example.com` }, token: `ma_${id}`, expiresAt: "2099-01-01T00:00:00Z" });
async function enter(id: string, address = server) {
  global.fetch = jest.fn().mockResolvedValue(login(id));
  const session = await signIn(address, `${id}@example.com`, "fictional");
  const account = connect(session, () => { void account.suspend(); });
  return { session, account };
}
/** Someone with a download, a queue, an unsent like and an unsent play. */
async function listener(id = "ada") {
  const { session, account } = await enter(id);
  await account.download(song);
  account.setOffline(true);
  account.client.write("player:queue", [song]);
  likeOutbox(account.client, async () => {}, () => {}).set(song.id, true);
  await account.client.request("/api/music/history", "POST", { eventId: "play", trackId: song.id });
  account.setOffline(false);
  return { session, account };
}
async function end(account: ReturnType<typeof connect>) {
  global.fetch = jest.fn().mockResolvedValue(answer(401, { error: "Sign in again." }));
  await expect(account.client.request("/api/browser-auth/session")).rejects.toThrow("Sign in again");
}

beforeEach(async () => { await Secure.deleteItemAsync(key); files.clear(); });
afterEach(() => { global.fetch = original; });

test("the same person signing back in finds downloads, queue and unsent changes", async () => {
  const { account } = await listener();
  await end(account);
  expect(await restore()).toMatchObject({ server, user: { id: "ada" } });
  expect(await restore()).not.toHaveProperty("token");
  expect(files.size).toBe(1);
  const { account: next } = await enter("ada");
  expect(next.downloads()).toEqual([song]);
  expect(await next.client.audio(song)).toEqual({ uri: [...files][0] });
  expect(next.client.read("player:queue")).toEqual([song]);
  expect(next.client.read("pendingLikes")).toEqual({ [song.id]: true });
  expect(next.pendingPlays()).toHaveLength(1);
});

test.each([["bob", server], ["ada", "https://other.example.com"]])("%s on %s sees nothing of the previous listener", async (id, address) => {
  const { session, account } = await listener();
  await end(account);
  const { session: other, account: next } = await enter(id, address);
  expect(other.scope).not.toBe(session.scope);
  expect(next.downloads()).toEqual([]);
  expect(next.client.read("pendingLikes")).toBeUndefined();
  expect(files.size).toBe(0);
  expect(connect(session, jest.fn()).downloads()).toEqual([]);
});

test("a failed write of the ended session loses nothing", async () => {
  const { account } = await listener();
  (Secure.setItemAsync as jest.Mock).mockRejectedValueOnce(new Error("locked"));
  await end(account);
  expect((await enter("ada")).account.downloads()).toEqual([song]);
});

test("shared web modules ask for the address they mean, without the time React Native adds for no-store", async () => {
  const { session } = await enter("ada");
  const asked = jest.fn(async (..._: unknown[]) => ({ status: 200 }));
  global.fetch = asked as unknown as typeof fetch;
  await connect(session, jest.fn()).client.fetch("/api/music/home", { cache: "no-store" });
  expect((asked.mock.calls[0][1] as RequestInit).cache).toBeUndefined();
});

test("a late refusal from an old connection does not end the session again", async () => {
  const { session } = await enter("ada");
  const expire = jest.fn(() => { void old.suspend(); });
  const old = connect(session, expire);
  let refuse = (_: unknown) => {};
  global.fetch = jest.fn(() => new Promise(resolve => { refuse = resolve; })) as unknown as typeof fetch;
  const late = old.client.fetch("/api/music/home");
  await old.suspend();
  await enter("ada");
  refuse({ status: 401 });
  await late;
  expect(expire).not.toHaveBeenCalled();
  expect(await restore()).toHaveProperty("token", "ma_ada");
});

test("a download left from the old connection cannot touch the new one's file", async () => {
  const { account } = await enter("ada");
  let finish = (_: unknown) => {};
  (FS.downloadAsync as jest.Mock).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const left = account.download(song);
  await Promise.resolve();
  await end(account);
  const { account: next } = await enter("ada");
  await expect(next.download(song)).rejects.toThrow("Already downloading.");
  finish({ status: 200, headers: { "content-type": "audio/mpeg" } });
  await expect(left).rejects.toThrow("Sign in again.");
  await next.download(song);
  expect(await next.client.audio(song)).toEqual({ uri: [...files][0] });
});

test("a download keeps its cover for offline use until nothing needs it", async () => {
  const { session, account } = await enter("ada");
  const cover = "https://covers.example.com/one", other = { ...song, id: song.id.replace(/1$/, "2"), thumb: cover };
  const image = async (uri: string, to: string, options?: object) => {
    files.add(to);
    if (uri === cover) expect(options).toBeUndefined();
    return { status: 200, headers: { "content-type": uri === cover ? "image/jpeg" : "audio/mpeg" } };
  };
  (FS.downloadAsync as jest.Mock).mockImplementation(image);
  await account.download({ ...song, thumb: cover });
  await account.download(other);
  expect(files.size).toBe(3);
  const next = connect(session, jest.fn());
  expect(files.has(next.client.url(cover))).toBe(true);
  await next.remove(song);
  expect(files.has(next.client.url(cover))).toBe(true);
  await next.remove(other);
  expect([files.size, next.client.url(cover)]).toEqual([0, cover]);
  await next.download(other);
  await next.removeAll();
  expect([files.size, next.downloads()]).toEqual([0, []]);
});

test("a song on its way during Remove all does not land afterwards", async () => {
  const { account } = await enter("ada");
  let finish = () => {};
  (FS.downloadAsync as jest.Mock).mockImplementationOnce((_uri: string, to: string) => new Promise(resolve => {
    finish = () => { files.add(to); resolve({ status: 200, headers: { "content-type": "audio/mpeg" } }); };
  }));
  const late = account.download(song);
  await new Promise(resolve => setImmediate(resolve));
  await account.removeAll();
  finish();
  await expect(late).rejects.toThrow("Download stopped.");
  expect([files.size, account.downloads()]).toEqual([0, []]);
});

test("a past expiry date on the phone does not stop downloads", async () => {
  const { session } = await listener();
  const account = connect({ ...session, expiresAt: "2001-01-01T00:00:00Z" }, jest.fn());
  account.setOffline(true);
  expect(await account.client.audio(song)).toEqual({ uri: [...files][0] });
});

test("signing out still clears everything", async () => {
  const { session, account } = await listener();
  global.fetch = jest.fn().mockResolvedValue(answer(200, { ok: true }));
  await account.logout();
  expect(await restore()).toBeNull();
  expect(files.size).toBe(0);
  expect(connect(session as SavedSession, jest.fn()).downloads()).toEqual([]);
});

test("signing out just after the session ended still clears everything", async () => {
  const { account } = await listener();
  await end(account);
  await account.logout();
  expect(await restore()).toBeNull();
  expect(files.size).toBe(0);
});

test("the app asks the same person to sign in again, also after a restart, and brings the music back", async () => {
  await listener();
  global.fetch = jest.fn().mockResolvedValue(answer(401, { error: "Sign in again." }));
  const first = render(<App />);
  const notice = "Sign in again as ada@example.com to keep your downloads.";
  await screen.findByText(notice);
  first.unmount();
  global.fetch = jest.fn(async (url: string) => String(url).endsWith("/login") ? login("ada") : answer(200, { likes: [] })) as unknown as typeof fetch;
  render(<App />);
  await screen.findByText(notice);
  expect(screen.getByLabelText("Mint server").props.value).toBe(server);
  expect(screen.getByLabelText("Email").props.value).toBe("ada@example.com");
  fireEvent.changeText(screen.getByLabelText("Password"), "fictional");
  await fireEventAsync.press(screen.getByText("Sign in"));
  expect(await screen.findByText("Signed in with Test recording")).toBeTruthy();
  await act(async () => {});
  screen.unmount();
});

test("a stopped server means saved pages and downloads, not an error; a broken page stays an error", async () => {
  const { account } = await enter("ada");
  const lost = jest.fn();
  account.onLost(lost);
  global.fetch = jest.fn().mockResolvedValueOnce(answer(200, { shelves: ["saved"] }));
  await account.client.request("/api/music/home");
  for (const status of [502, 503, 504, 530]) {
    global.fetch = jest.fn().mockResolvedValue(answer(status, null));
    expect(await account.client.request("/api/music/home")).toEqual({ shelves: ["saved"] });
    await expect(account.client.request("/api/music/likes?page=0")).rejects.toThrow();
  }
  expect(lost).toHaveBeenCalledTimes(8);
  global.fetch = jest.fn().mockResolvedValue(answer(500, { error: "Broken" }));
  await expect(account.client.request("/api/music/home")).rejects.toThrow("Broken");
  expect(lost).toHaveBeenCalledTimes(8);
});

test("answers are kept for offline, except to what somebody typed", async () => {
  const { session } = await enter("ada"), { client } = connect(session, jest.fn());
  const paths = ["/api/music/library?q=", "/api/player/catalog?kind=library&q=sol&size=5"];
  global.fetch = jest.fn(async () => Response.json({ ok: true })) as unknown as typeof fetch;
  for (const path of paths) await client.request(path);
  expect(paths.map(path => client.read(`get:${path}`))).toEqual([{ ok: true }, undefined]);
});

test("the app goes offline when Mint stops while it is open", async () => {
  await listener();
  let status = 200;
  global.fetch = jest.fn(async () => answer(status, status === 200 ? { likes: [] } : null)) as unknown as typeof fetch;
  render(<App />);
  expect(await screen.findByText("Signed in with Test recording")).toBeTruthy();
  await act(async () => {});
  status = 503;
  await act(async () => { await mockShared.client.request("/api/music/stations").catch(() => {}); });
  expect(await screen.findByText("Offline with Test recording")).toBeTruthy();
  expect(await restore()).toHaveProperty("token");
  screen.unmount();
});

/** A server whose answers wait until the test gives them. */
async function waiting() {
  const { account } = await enter("ada");
  const calls: { path: string; method: string; reply(body: unknown): Promise<void> }[] = [];
  global.fetch = jest.fn((url: string, init: { method: string }) => new Promise(resolve => calls.push({
    path: new URL(url).pathname, method: init.method, reply: async body => { resolve(answer(200, body)); await new Promise(done => setImmediate(done)); },
  }))) as never;
  return { client: account.client, calls };
}

test("parts of a page share one question, but not across a change", async () => {
  const { client, calls } = await waiting(), path = "/api/music/albums";
  const first = client.request(path), second = client.request(path);
  expect(calls).toHaveLength(1);
  const change = client.request(`${path}/1`, "PUT");
  const after = client.request(path);
  expect(calls).toHaveLength(3);
  await calls[2].reply({ albums: [1] });
  // The first question is answered last: whoever asked gets it, but it isn't kept.
  await calls[0].reply({ albums: [] });
  expect(await Promise.all([first, second, after])).toEqual([{ albums: [] }, { albums: [] }, { albums: [1] }]);
  expect(client.read(`get:${path}`)).toEqual({ albums: [1] });
  await calls[1].reply({ saved: true });
  await change;
  // The kept list is asked for again by itself.
  await new Promise(done => setTimeout(done, 600));
  expect(calls).toHaveLength(4);
  await calls[3].reply({ albums: [1, 2] });
  expect(client.read(`get:${path}`)).toEqual({ albums: [1, 2] });
});

test("found lyrics aren't asked for again, missing ones are", async () => {
  const { client, calls } = await waiting(), path = "/api/player/lyrics/1";
  const none = client.request(path);
  await calls[0].reply({ lyrics: null });
  await none;
  const some = client.request(path);
  expect(calls).toHaveLength(2);
  await calls[1].reply({ lyrics: "La" });
  await some;
  expect(await client.request(path)).toEqual({ lyrics: "La" });
  expect(calls).toHaveLength(2);
});
