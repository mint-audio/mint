import React from "react";
import { AppState } from "react-native";
import { act, fireEvent, render, screen } from "@testing-library/react-native";

process.env.EXPO_PUBLIC_MINT_BUILD = "5";
jest.mock("@expo/vector-icons/Ionicons", () => () => null);
import { Platform } from "react-native";
import { UpdateCard, UpdateRow } from "../src/features/settings/update";

it("notices a new version when the app comes back to the front, and when asked", async () => {
  Platform.OS = "android";
  let build = 5, asked = 0;
  const heard: ((state: string) => void)[] = [];
  jest.spyOn(AppState, "addEventListener").mockImplementation(((_: string, listen: (state: string) => void) => { heard.push(listen); return { remove() {} }; }) as never);
  const client = { server: "https://mint.test", read: () => undefined, write() {}, request: async () => { asked++; return { android: { version: "1.0.0", build, bytes: 1 } }; } } as never;
  const props = { client, offline: false, notify() {} };
  const view = render(<UpdateCard {...props} />);
  await act(async () => {});
  expect(screen.queryByText("Update Mint")).toBeNull();
  build = 6;
  await act(async () => heard.forEach(listen => listen("background")));
  expect(asked).toBe(1);
  await act(async () => heard.forEach(listen => listen("active")));
  expect(screen.getByText("Update Mint")).toBeTruthy();
  view.unmount();

  build = 5;
  render(<UpdateRow {...props} />);
  await act(async () => {});
  build = 6;
  await act(async () => { fireEvent.press(screen.getByText("Check for updates")); });
  expect(screen.getByText("Update Mint")).toBeTruthy();
});
