import React from "react";
import { AppState, Platform } from "react-native";
import { act, render } from "@testing-library/react-native";
import { useDeviceSync } from "../src/features/settings/sync";
import type { NativePlayer } from "../src/features/player/engine";
import type { Client } from "../src/types";

let mockNetwork: (state: object) => void = () => {};
jest.mock("@react-native-community/netinfo", () => ({ addEventListener: (listen: typeof mockNetwork) => { mockNetwork = listen; return () => {}; } }));

const flush = () => act(async () => { for (let i = 0; i < 5; i++) await new Promise(resolve => setImmediate(resolve)); });

beforeEach(() => {
  // Timers never fire, as behind Android's lock screen.
  jest.useFakeTimers({ doNotFake: ["nextTick", "setImmediate", "queueMicrotask"] });
  jest.spyOn(AppState, "addEventListener").mockReturnValue({ remove() {} } as never);
  Object.defineProperty(AppState, "currentState", { configurable: true, get: () => "background" });
  Platform.OS = "android";
});
afterEach(() => {
  jest.useRealTimers();
  jest.restoreAllMocks();
  Object.defineProperty(AppState, "currentState", { configurable: true, get: () => "active" });
});

/** A phone in the background and the server's side of its long poll. */
function setup() {
  const open: { answer(command?: object): void; drop(): void }[] = [], acks: { success: boolean }[] = [];
  const client = {
    read: () => undefined,
    request: (path: string, _method: string, body: never) => {
      if (path.endsWith("/poll")) return new Promise((resolve, reject) => {
        if ((body as { wait: boolean }).wait) open.push({ answer: command => resolve({ command: command ?? null }), drop: () => reject(new Error("Network request failed")) });
        else resolve({ command: null });
      });
      if (path.endsWith("/ack")) acks.push(body);
      return Promise.resolve(path === "/api/devices" ? _method === "POST" ? { id: "phone", token: "t" } : [] : {});
    },
  } as unknown as Client;
  const song = { id: "a", title: "First", order: 0 };
  function Phone({ playing, offline = false }: { playing: boolean; offline?: boolean }) {
    const [on, setOn] = React.useState(playing);
    React.useEffect(() => setOn(playing), [playing]);
    const player = { queue: [song], index: 0, current: song, position: 5, duration: 90, playing: on, volume: 100, speed: 1,
      shuffle: false, repeat: 0, toggle: () => setOn(value => !value) } as unknown as NativePlayer;
    useDeviceSync({ client, player, offline, notify() {} });
    return null;
  }
  return { open, acks, Phone };
}

test("a phone paused in the background can be played from another device for ten minutes", async () => {
  const { open, acks, Phone } = setup();
  const view = render(<Phone playing />);
  await flush();
  view.rerender(<Phone playing={false} />);
  await flush();
  open.shift()!.answer();
  await flush();
  expect(open).toHaveLength(1);
  jest.setSystemTime(Date.now() + 5 * 60_000);
  open.shift()!.answer({ id: "c", deviceId: "phone", sequence: 1, expiresAt: new Date(Date.now() + 20_000).toISOString(), command: { action: "play" } });
  await flush();
  expect(acks).toEqual([expect.objectContaining({ success: true, state: expect.objectContaining({ playing: true }) })]);
  view.rerender(<Phone playing />);
  view.rerender(<Phone playing={false} />);
  await flush();
  jest.setSystemTime(Date.now() + 11 * 60_000);
  open.shift()!.answer();
  await flush();
  expect(open).toHaveLength(0);
  view.unmount();
});

test("a background phone tries again once by itself, then when the network changes", async () => {
  const { open, Phone } = setup();
  const view = render(<Phone playing />);
  await flush();
  open.shift()!.drop();
  await flush();
  expect(open).toHaveLength(1);
  open.shift()!.drop();
  await flush();
  expect(open).toHaveLength(0);
  mockNetwork({ isConnected: true });
  await flush();
  expect(open).toHaveLength(1);
  view.unmount();
});

test("a paused phone that changes networks is reachable again", async () => {
  const { open, Phone } = setup();
  const view = render(<Phone playing />);
  await flush();
  view.rerender(<Phone playing={false} />);
  view.rerender(<Phone playing={false} offline />);
  await flush();
  open.length = 0;
  view.rerender(<Phone playing={false} />);
  await flush();
  expect(open).toHaveLength(1);
  view.unmount();
});

test("an iPhone paused in the background stops answering, because iOS stops the app", async () => {
  Platform.OS = "ios";
  const { open, Phone } = setup();
  const view = render(<Phone playing />);
  await flush();
  view.rerender(<Phone playing={false} />);
  await flush();
  open.shift()!.answer();
  await flush();
  expect(open).toHaveLength(0);
  view.unmount();
});
