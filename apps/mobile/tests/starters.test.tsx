import React from "react";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { Starters } from "../src/features/discover/Starters";
import type { ScreenProps } from "../src/types";

jest.mock("../src/ui/icons", () => ({ Check: "Check" }));
jest.mock("../src/ui/primitives", () => {
  const { Text } = require("react-native");
  return { TileArt: "Art", Button: ({ label, onPress, disabled }: { label: string; onPress(): void; disabled?: boolean }) =>
    <Text disabled={disabled} onPress={onPress}>{label}</Text> };
});

const artists = ["Alpha", "Beta", "Gamma"].map(title => ({ kind: "ytArtist", id: `UC-${title}`, title }));

async function show(answer: (path: string, method?: string, body?: unknown) => Promise<unknown>) {
  const request = jest.fn(answer), notify = jest.fn(), go = jest.fn(), reload = jest.fn();
  render(<Starters screen={{ client: { request, url: (path: string) => path }, notify, go } as unknown as ScreenProps} reload={reload} />);
  await act(async () => {});
  return { request, notify, go, reload };
}

it("saves the picked artists in order and loads Home again", async () => {
  let online = false;
  const { request, notify, reload } = await show(async (_, method = "GET") => {
    if (method === "PUT" && !online) throw new Error("offline");
    return { artists };
  });
  for (const name of ["Gamma", "Beta", "Alpha", "Beta"]) fireEvent.press(ui.getByLabelText(name));
  await act(async () => { fireEvent.press(ui.getByText("Done")); });
  expect(notify).toHaveBeenCalledWith("Your artists weren’t saved. Try again.");
  expect(reload).not.toHaveBeenCalled();
  // What was picked is still there.
  online = true;
  await act(async () => { fireEvent.press(ui.getByText("Done")); });
  expect(request).toHaveBeenLastCalledWith("/api/music/starters", "PUT", { artists: [{ id: "UC-Gamma", name: "Gamma" }, { id: "UC-Alpha", name: "Alpha" }] });
  expect(reload).toHaveBeenCalledTimes(1);
  ui.getByText("Your artists are saved");
});

it("offers the search when skipped, and when there are no artists to show", async () => {
  const { go } = await show(async () => ({ artists }));
  expect(ui.getByText("Done").props.disabled).toBe(true);
  fireEvent.press(ui.getByText("Skip"));
  fireEvent.press(ui.getByText("Search"));
  expect(go).toHaveBeenCalledWith({ kind: "search" });
  ui.unmount();
  await show(async () => { throw new Error("offline"); });
  ui.getByText("Start by searching for an artist you love");
});
