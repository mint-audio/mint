import React from "react";
import { render, waitFor } from "@testing-library/react-native";
import { remote } from "../src/features/player/remote";
import { useDeviceSync, type SyncProps } from "../src/features/settings/sync";

jest.mock("@react-native-community/netinfo", () => ({ addEventListener: () => () => {} }));

const id = (n: number) => `12345678-1234-4234-8234-00000000000${n}`;
const songs = [1, 2, 3, 4].map(n => ({ id: id(n), title: `Song ${n}`, artist: "Artist", order: n - 1 }));

/** Delivers one command to a phone that plays a queue of its own and returns what it answered. */
async function deliver(edit: object, sent: object = { action: "queue-edit", edit }) {
  const player = { queue: songs, index: 0, current: songs[0], playing: true, loading: false, position: 5, duration: 100, volume: 50,
    speed: 1, shuffle: false, repeat: 0, move: jest.fn(), remove: jest.fn(), select: jest.fn(), clearUpcoming: jest.fn(), enqueue: jest.fn(), sleep: jest.fn(),
    next: jest.fn(), configure: jest.fn(), transfer: jest.fn() };
  let command: object | null = { id: id(8), deviceId: id(9), sequence: 1, expiresAt: new Date(Date.now() + 20_000).toISOString(), command: sent };
  const acks: { success: boolean; error?: string }[] = [];
  const client = { read: () => "Phone", request: jest.fn(async (path: string, _method?: string, body?: { success: boolean }) => {
    if (path === "/api/devices") return { id: id(9), token: "token" };
    if (path === "/api/player/items") return { items: [songs[3]] };
    if (path.endsWith("/ack")) { acks.push(body!); return {}; }
    if (!path.endsWith("/poll")) return {};
    const next = command;
    command = null;
    return next ? { command: next } : new Promise(() => {});
  }) };
  const Phone = () => { useDeviceSync({ client, player, offline: false, notify: () => {} } as unknown as SyncProps); return null; };
  const screen = await render(<Phone />);
  await waitFor(() => expect(acks).toHaveLength(1));
  await screen.unmount();
  return { player, ack: acks[0] };
}

test("a phone's own queue can be edited from another device", async () => {
  const down = await deliver({ action: "move", index: 1, trackId: id(2), before: 3 });
  expect(down.player.move).toHaveBeenCalledWith(1, 2);
  expect(down.ack.success).toBe(true);
  const up = await deliver({ action: "move", index: 3, trackId: id(4), before: 1 });
  expect(up.player.move).toHaveBeenCalledWith(3, 1);
  expect((await deliver({ action: "remove", index: 2, trackId: id(3) })).player.remove).toHaveBeenCalledWith(2);
  expect((await deliver({ action: "play", index: 2, trackId: id(3) })).player.select).toHaveBeenCalledWith(2);
  expect((await deliver({ action: "clear" })).player.clearUpcoming).toHaveBeenCalled();
  expect((await deliver({ action: "append", trackId: id(4), next: true })).player.enqueue).toHaveBeenCalledWith(songs[3], true);
});

test("a sleep timer from another device is set here", async () => {
  const set = await deliver({}, { action: "sleep", value: 30 });
  expect(set.player.sleep).toHaveBeenCalledWith(30);
  expect(set.ack.success).toBe(true);
});

test("in a Jam, another device skips for the Jam and can't replace its songs", async () => {
  const skip = jest.fn(), leave = remote.onSkip(skip);
  const next = await deliver({}, { action: "next" });
  expect(skip).toHaveBeenCalledWith("next");
  expect(next.player.next).not.toHaveBeenCalled();
  const moved = await deliver({}, { action: "handoff", handoff: { queue: [id(4)], currentIndex: 0, position: 0, playing: false, shuffle: false, repeat: 0 } });
  expect(moved.ack).toMatchObject({ success: false, error: "That phone is in a Jam." });
  expect(moved.player.transfer).not.toHaveBeenCalled();
  leave();
  expect((await deliver({}, { action: "next" })).player.next).toHaveBeenCalled();
});

test("an edit for a queue that changed is refused", async () => {
  const { player, ack } = await deliver({ action: "remove", index: 2, trackId: id(2) });
  expect(player.remove).not.toHaveBeenCalled();
  expect(ack).toMatchObject({ success: false, error: "The queue changed. Try again." });
});
