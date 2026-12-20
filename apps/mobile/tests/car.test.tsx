import { AppRegistry } from "react-native";

const song = { id: "a", title: "First", artist: "Test", order: 0 };
const mockState = { queue: [song], index: 0, playing: false, loading: false, position: 0, duration: 90, speed: 1 };
const mockEngine = { snapshot: () => mockState, subscribe: jest.fn(() => jest.fn()), controls: { play: jest.fn(), toggle: jest.fn(), next: jest.fn(), follow: jest.fn() } };
const mockRelease = jest.fn(), mockRestore = jest.fn();
const mockAccount = { closed: () => false, client: { url: () => "", read: () => [song] } };
let mockListener: ((event: { op: string; arg: string; id: number }) => void) | undefined;
const mockNative = {
  addListener: (_: string, fn: typeof mockListener) => { mockListener = fn; return { remove() { mockListener = undefined; } }; },
  mintCarReady: jest.fn(), mintCarAnswer: jest.fn(), mintCarState: jest.fn(), mintCarNotice: jest.fn(), mintCarChanged: jest.fn(), mintCarSave: jest.fn(), mintCarBrowsed: jest.fn(),
};
jest.mock("expo-modules-core", () => ({ requireOptionalNativeModule: () => mockNative }));
jest.mock("../src/services/client", () => ({ restore: () => mockRestore(), share: () => mockAccount }));
jest.mock("../src/features/player/usePlayer", () => ({ holdPlayer: () => ({ engine: mockEngine, release: mockRelease }) }));

const settle = () => new Promise(resolve => setImmediate(resolve));
let task: () => Promise<void>;

beforeAll(() => {
  jest.replaceProperty(require("react-native").Platform, "OS", "android");
  const register = jest.spyOn(AppRegistry, "registerHeadlessTask").mockImplementation((_, provider) => { task = provider() as typeof task; });
  require("../src/features/car/host");
  expect(register).toHaveBeenCalledWith("MintCar", expect.any(Function));
});
beforeEach(() => jest.clearAllMocks());

test("a car lists and plays songs with the app closed, and lets the player go when it leaves", async () => {
  mockRestore.mockResolvedValue({ token: "ma_test" });
  let ended = false;
  void task().then(() => { ended = true; });
  expect(mockNative.mintCarReady).toHaveBeenCalled();
  mockListener!({ op: "children", arg: "downloads", id: 7 });
  await settle();
  expect(mockRestore).toHaveBeenCalledTimes(1);
  expect(JSON.parse(mockNative.mintCarState.mock.calls[0][0]).queue[0].title).toBe("First");
  expect(mockNative.mintCarAnswer).toHaveBeenCalledWith(7, expect.stringContaining("downloads/0/a"), null, false);
  mockListener!({ op: "open", arg: "downloads/0/a", id: 0 });
  mockListener!({ op: "next", arg: "", id: 0 });
  await settle();
  expect(mockEngine.controls.play).toHaveBeenCalledWith([song], 0);
  expect(mockEngine.controls.next).toHaveBeenCalled();
  mockListener!({ op: "open", arg: "downloads/4/gone", id: 0 });
  await settle();
  expect(mockNative.mintCarNotice).toHaveBeenCalledWith("Nothing here is ready to play yet.");
  mockListener!({ op: "end", arg: "", id: 0 });
  await settle();
  expect(mockRelease).toHaveBeenCalledTimes(1);
  expect(ended).toBe(true);
});

test("a song picked in the car ends playing along", async () => {
  mockRestore.mockResolvedValue({ token: "ma_test" });
  const along = require("../src/features/devices/along").alongFor(mockAccount.client);
  along.join("friend");
  void task();
  mockListener!({ op: "open", arg: "downloads/0/a", id: 0 });
  await settle();
  expect(along.on).toBe(false);
  expect(mockEngine.controls.follow).toHaveBeenCalledWith(null);
  expect(mockEngine.controls.play).toHaveBeenCalledWith([song], 0);
  mockListener!({ op: "end", arg: "", id: 0 });
});

test("a signed-out phone asks for a sign-in instead of an empty list", async () => {
  // An ended session keeps its music on the phone, without a token.
  mockRestore.mockResolvedValue({ scope: "ada" });
  void task();
  mockListener!({ op: "children", arg: "liked", id: 8 });
  await settle();
  expect(mockNative.mintCarAnswer).toHaveBeenCalledWith(8, null, "Open Mint on your phone to sign in.", true);
  mockListener!({ op: "end", arg: "", id: 0 });
});

test("in a Jam, the car skips for the Jam and doesn't start its own music", async () => {
  mockRestore.mockResolvedValue({ token: "ma_test" });
  const { remote } = require("../src/features/player/remote"), skip = jest.fn(), leave = remote.onSkip(skip);
  void task();
  mockListener!({ op: "next", arg: "", id: 0 });
  mockListener!({ op: "open", arg: "downloads/0/a", id: 0 });
  await settle();
  expect(skip).toHaveBeenCalledWith("next");
  expect(mockEngine.controls.next).not.toHaveBeenCalled();
  expect(mockEngine.controls.play).not.toHaveBeenCalled();
  expect(mockNative.mintCarNotice).toHaveBeenCalledWith("Leave the Jam to play on your own.");
  leave();
  mockListener!({ op: "end", arg: "", id: 0 });
});

test("the lists are kept for a car on Bluetooth once an hour, and playlists only after a car looked inside", async () => {
  const { keepCarLists, dropCarLists } = require("../src/features/car/host");
  const request = jest.fn(async (path: string) => {
    if (path.includes("stations")) throw new Error("offline");
    const song = { id: "x", title: "X", artist: "Y", stage: "ready" };
    if (path.includes("/p1")) return { entries: [{ entryId: "e", track: song }], hasMore: false, entryTotal: 1 };
    return path.includes("collections") ? { collections: [{ id: "p1", title: "Drive" }] } : { tracks: [song], nextPage: null };
  });
  const client = { ...mockAccount.client, request };
  const saved = () => mockNative.mintCarSave.mock.calls.map(call => call[0]);
  mockNative.mintCarBrowsed.mockReturnValue(false);
  await keepCarLists(client);
  expect(saved()).toContain("downloads");
  expect(saved()).toContain("playlists");
  expect(saved()).not.toContain("playlist:p1");
  await keepCarLists(client);
  expect(saved().filter(list => list === "downloads")).toHaveLength(1);
  dropCarLists();
  mockNative.mintCarBrowsed.mockReturnValue(true);
  await keepCarLists(client);
  expect(saved()).toContain("playlist:p1");
  dropCarLists();
  // Signed out halfway: nothing more is written.
  mockNative.mintCarSave.mockClear();
  const going = keepCarLists(client);
  dropCarLists();
  await going;
  expect(mockNative.mintCarSave).not.toHaveBeenCalled();
});
