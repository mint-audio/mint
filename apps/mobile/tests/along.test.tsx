import React from "react";
import { act, render } from "@testing-library/react-native";
import { alongFor, usePlayAlong } from "../src/features/devices/along";
import type { NativePlayer } from "../src/features/player/engine";
import type { Client } from "../src/types";

test("joining someone after a sleep timer plays along; a timer that ends later leaves", async () => {
  const client = { request: () => new Promise(() => {}) } as unknown as Client, along = alongFor(client);
  const sleepUntil = jest.fn(), follow = jest.fn();
  function Phone({ slept }: { slept?: boolean }) {
    const player = { queue: [], index: 0, playing: false, position: 0, duration: 0, speed: 1, slept, sleepUntil, follow } as unknown as NativePlayer;
    usePlayAlong(client, player, "phone", false, async () => {});
    return null;
  }
  const view = await render(<Phone slept />);
  await act(async () => along.join("friend"));
  await view.rerender(<Phone slept />);
  expect(along.person).toBe("friend");
  expect(sleepUntil).toHaveBeenCalledWith(null);
  await view.rerender(<Phone />);
  await view.rerender(<Phone slept />);
  expect(along.on).toBe(false);
  expect(follow).toHaveBeenCalledWith(null);
  await view.unmount();
});
