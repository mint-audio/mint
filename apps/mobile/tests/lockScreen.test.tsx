import React from "react";
import { AppState, Platform } from "react-native";
import { act, render } from "@testing-library/react-native";
import type { NativePlayer } from "../src/features/player/engine";
import type { Client } from "../src/types";

const mockSent: (string | null)[] = [];
let mockPress: (event: { op: string; arg: string }) => void = () => {};
jest.mock("expo-modules-core", () => ({ ...jest.requireActual("expo-modules-core"), requireOptionalNativeModule: () => ({
  addListener: (_: string, listener: typeof mockPress) => { mockPress = listener; return { remove() {} }; },
  // Android answers with true.
  mintDevice: (state: string | null) => { mockSent.push(state); return true; },
}) }));

let useDeviceLockScreen: typeof import("../src/features/devices/lockScreen").useDeviceLockScreen;
let lockScreen: typeof import("../src/features/devices/lockScreen").lockScreen;
let app = "active";
beforeAll(() => {
  Platform.OS = "android";
  Object.defineProperty(AppState, "currentState", { configurable: true, get: () => app });
  ({ useDeviceLockScreen, lockScreen } = require("../src/features/devices/lockScreen"));
});
beforeEach(() => { jest.useFakeTimers(); mockSent.length = 0; app = "active"; });
afterEach(() => jest.useRealTimers());

const client = { url: (path?: string) => path ?? "" } as Client;
const songs = ["First", "Second"].map((title, order) => ({ id: `${order}`, title, artist: "Test", duration: 90_000, order }));

function setup() {
  const calls: unknown[] = [];
  const player = (fields: Partial<NativePlayer>) => {
    const index = fields.index ?? 0;
    return { queue: songs, index, current: songs[index], position: 0, duration: 90, playing: true, loading: false, volume: 40, speed: 1.5,
      device: { id: "laptop", name: "Laptop" }, toggle: () => calls.push("toggle"), next: () => calls.push("next"),
      configure: (settings: object) => calls.push(settings), lendLockScreen: (on: boolean) => calls.push(`lend ${on}`), ...fields } as unknown as NativePlayer;
  };
  function Screen(fields: Partial<NativePlayer>) { useDeviceLockScreen(client, player(fields)); return null; }
  return { calls, Screen };
}

test("the lock screen follows and controls the device that plays, and is given back when it stops", () => {
  const { calls, Screen } = setup();
  const view = render(<Screen />);
  expect(JSON.parse(mockSent[0]!)).toMatchObject({ index: 0, playing: true, speed: 1, volume: 40, queue: [{ title: "First" }, { title: "Second" }] });
  expect(lockScreen.shown).toBe(true);
  view.rerender(<Screen />);
  expect(mockSent).toHaveLength(1);
  app = "background";
  view.rerender(<Screen current={undefined} loading queue={[]} />);
  expect(mockSent).toHaveLength(1);
  view.rerender(<Screen index={1} volume={50} />);
  expect(JSON.parse(mockSent[1]!)).toMatchObject({ index: 1, volume: 50 });
  mockPress({ op: "resume", arg: "" });
  mockPress({ op: "pause", arg: "" });
  mockPress({ op: "next", arg: "" });
  mockPress({ op: "volume", arg: "55" });
  expect(calls).toEqual(["lend true", "toggle", "next", { volume: 55 }]);
  view.rerender(<Screen device={undefined} playing={false} />);
  expect(mockSent[2]).toBeNull();
  expect(calls.at(-1)).toBe("lend false");
  expect(lockScreen.shown).toBe(false);
  // Android wouldn't let it start from here.
  view.rerender(<Screen />);
  expect(mockSent).toHaveLength(3);
  view.unmount();
});

test("a device paused for ten minutes leaves the lock screen", () => {
  const { Screen } = setup();
  const view = render(<Screen />);
  view.rerender(<Screen playing={false} />);
  act(() => { jest.advanceTimersByTime(9 * 60_000); });
  expect(lockScreen.shown).toBe(true);
  act(() => { jest.advanceTimersByTime(2 * 60_000); });
  expect(lockScreen.shown).toBe(false);
  expect(mockSent.at(-1)).toBeNull();
  view.unmount();
});
