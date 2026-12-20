import React from "react";
import { Text } from "react-native";
import { act, fireEvent, render, screen } from "@testing-library/react-native";

jest.mock("../src/ui/icons", () => new Proxy({}, { get: (_, name) => name === "__esModule" ? true : () => null }));
jest.mock("expo-linear-gradient", () => ({ LinearGradient: ({ children }: { children: React.ReactNode }) => children }));
const mockShown: { node: React.ReactNode } = { node: null };
jest.mock("../src/ui/sheets", () => ({
  Sheet: ({ children }: { children: React.ReactNode }) => children,
  useSheet: () => (draw: (close: () => void) => React.ReactNode) => { mockShown.node = draw(() => { mockShown.node = null; }); },
}));
import { AssistantButton, AssistantProvider } from "../src/features/help/assistant";

const asked: [string, string | undefined, unknown][] = [];
const client = (enabled: boolean) => ({ server: "https://mint.test", request: async (path: string, method?: string, body?: unknown) => {
  asked.push([path, method, body]);
  if (path === "/api/assistant") return { enabled, left: 40, daily: 100 };
  if (path === "/api/assistant/messages") return { chat: "c1", left: 39 };
  return { id: "c1", title: "Old", rev: 2, busy: false, live: null, left: 39, messages: [{ kind: "you", text: "Delete it" }, { kind: "mint", text: "Shall I delete **Old**?" }], ask: { id: "s1", title: "Delete a playlist", details: {} } };
} }) as never;
const push = { current: jest.fn() };
const draw = async (enabled: boolean) => { render(<AssistantProvider client={client(enabled)} offline={false} push={push}><AssistantButton /><Text>Page</Text></AssistantProvider>); await act(async () => {}); };

it("shows nothing on a Mint without an assistant", async () => {
  await draw(false);
  expect(screen.queryByLabelText("Ask Mint")).toBeNull();
});

it("sends what was typed and passes on the yes", async () => {
  await draw(true);
  fireEvent.press(screen.getByLabelText("Ask Mint"));
  render(<>{mockShown.node}</>);
  fireEvent.changeText(screen.getByLabelText("Message"), "Delete it");
  await act(async () => { fireEvent.press(screen.getByLabelText("Send")); });
  await act(async () => { await new Promise(done => setTimeout(done, 20)); });
  expect(asked.find(([path]) => path === "/api/assistant/messages")?.[2]).toMatchObject({ text: "Delete it" });
  await act(async () => { fireEvent.press(screen.getByText("Yes, do it")); });
  expect(asked.find(([path]) => path.endsWith("/answer"))).toEqual(["/api/assistant/chats/c1/answer", "POST", { id: "s1", allow: true }]);
});
