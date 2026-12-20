import React from "react";
import { act, fireEvent, render, screen as ui } from "@testing-library/react-native";
import { AroundPage, PeopleMatches, ProfilePage } from "../src/screens/ProfileScreen";
import type { ScreenProps } from "../src/types";

jest.mock("../src/ui/icons", () => new Proxy({}, { get: () => "Icon" }));
jest.mock("@react-navigation/native", () => ({ useFocusEffect: (run: () => void) => require("react").useEffect(run, [run]) }));
jest.mock("../src/ui/cards", () => {
  const { Text, View } = require("react-native");
  const Names = ({ tiles, title }: { tiles: { id: string; title: string }[]; title?: string }) => <View>{!!title && <Text>{title}</Text>}{tiles.map(tile => <Text key={tile.id}>{tile.title}</Text>)}</View>;
  return { Cards: Names, CardGrid: ({ header, tiles }: { header: React.ReactNode; tiles: { id: string; title: string }[] }) => <View>{header}<Names tiles={tiles} /></View> };
});
jest.mock("../src/ui/headers", () => {
  const { Text } = require("react-native");
  return { Heading: ({ title, subtitle }: { title: string; subtitle?: string }) => <Text>{title}{subtitle}</Text>, Pill: ({ label, onPress }: { label: string; onPress(): void }) => <Text onPress={onPress}>{label}</Text> };
});
jest.mock("../src/ui/share", () => ({ sharePage: () => undefined }));
jest.mock("../src/ui/sheets", () => ({ useSheet: () => () => {} }));
jest.mock("../src/ui/switch", () => ({ Switch: "Switch" }));
jest.mock("../src/features/social/avatar", () => ({ Avatar: () => null, PeopleContext: require("react").createContext(null) }));
jest.mock("../src/features/social/people", () => ({ ListeningNow: () => null }));

const ada = "0f0e0d0c-0b0a-4908-8706-050403020100", bo = "0f0e0d0c-0b0a-4908-8706-050403020101";
const settle = () => act(async () => { await Promise.resolve(); await Promise.resolve(); });

function setup(route: object, me = false) {
  let following = false;
  const asked: string[] = [], go = jest.fn();
  const person = () => ({ userId: ada, name: "Ada", me, following, followers: following ? 3 : 2 });
  const request = async (path: string, method = "GET") => {
    asked.push(`${method} ${path}`);
    if (path.endsWith("/follow")) { following = method === "PUT"; return { following }; }
    if (path.endsWith("/followers")) return { name: "Ada", people: [{ ...person(), userId: bo, name: "Bo" }] };
    if (path.startsWith("/api/people/find")) return { people: path.endsWith("=ad") ? [person()] : [] };
    return { ...person(), follows: 1, since: 1, artists: [{ name: "Band", artworkUrl: "/a" }],
      playlists: me ? [] : [{ id: bo, title: "Road trip", description: "", artworkUrl: null, artworkUrls: [], songs: 4, saved: false }] };
  };
  const client = { request, url: (path: string) => path, read: () => undefined, write: () => {} };
  return { asked, go, screen: { client, go, route, offline: false, notify: jest.fn() } as unknown as ScreenProps };
}

it("shows what a member shares, and follows them", async () => {
  const { screen, asked, go } = setup({ kind: "member", id: ada });
  render(<ProfilePage screen={screen} />); await settle();
  for (const text of ["Ada", "2 followers", "1 following", "Road trip", "Top artists this month", "Band"]) expect(ui.getByText(text)).toBeTruthy();
  fireEvent.press(ui.getByText("Follow")); await settle();
  expect(asked).toContain(`PUT /api/people/${ada}/follow`);
  expect(ui.getByText("3 followers") && ui.getByText("Following")).toBeTruthy();
  fireEvent.press(ui.getByText("3 followers"));
  expect(go).toHaveBeenCalledWith({ kind: "member", id: ada, page: "followers", title: "Ada’s followers" });
});

it("helps you fill your own page", async () => {
  const { screen } = setup({ kind: "member", id: ada }, true);
  render(<ProfilePage screen={screen} />); await settle();
  expect(ui.getByText("Choose the playlists others may see here.") && ui.getByText("Edit profile")).toBeTruthy();
  expect(ui.queryByText("Follow")).toBeNull();
});

it("finds people by name and opens their page", async () => {
  const { screen, go } = setup({ kind: "search" });
  const view = render(<PeopleMatches only screen={screen} typed="ad" />); await settle();
  fireEvent.press(ui.getByLabelText("Ada, 2 followers"));
  expect(go).toHaveBeenCalledWith({ kind: "member", id: ada, title: "Ada" });
  view.rerender(<PeopleMatches only screen={screen} typed="zz" />); await settle();
  expect(ui.getByText(/No one here has that name/)).toBeTruthy();
  view.unmount();
  const list = setup({ kind: "member", id: ada, page: "followers" });
  render(<AroundPage screen={list.screen} />); await settle();
  expect(ui.getByText("Bo")).toBeTruthy();
});
