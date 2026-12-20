import React from "react";
import { Linking, Text } from "react-native";
import { act, fireEvent, render, screen } from "@testing-library/react-native";

jest.mock("../src/ui/icons", () => new Proxy({}, { get: (_, name) => name === "__esModule" ? true : () => null }));
jest.mock("expo-linear-gradient", () => ({ LinearGradient: ({ children }: { children: React.ReactNode }) => children }));
jest.mock("../src/ui/sheets", () => {
  const R = jest.requireActual("react"), { Text: Words } = jest.requireActual("react-native"), Host = R.createContext(() => {});
  return {
    Sheet: ({ title, children }: any) => R.createElement(R.Fragment, null, R.createElement(Words, null, title), children),
    SheetHost: ({ children }: any) => { const [node, set] = R.useState(null); return R.createElement(Host.Provider, { value: R.useCallback((draw: any) => set(draw(() => set(null))), []) }, children, node); },
    useSheet: () => R.useContext(Host),
  };
});
import { upgrades } from "../src/services/transport";
import { SheetHost } from "../src/ui/sheets";
import { PlanHost } from "../src/features/plan/PlanHost";

const plan = { id: "max", name: "Max", blurb: "Everything", badge: "", points: [], quality: "best", perks: { mix: true }, month: 999, year: 9900, trialDays: 14, highlighted: true };
const billing = { available: true, selling: true, test: true, currency: "usd", everything: false, plan: null, locked: false, quality: "small", perks: {}, paying: false, trial: true, membership: null, plans: [plan], offers: [], extra: [{ id: "sing", name: "Sing it yourself", pitch: "With the words on screen." }] };
const asked: [string, unknown][] = [];
const client = (missing: object[]) => ({ server: "https://mint.test", request: async (path: string, _method?: string, body?: unknown) => {
  asked.push([path, body]);
  if (path === "/api/legal" || path === "/api/legal/accept") return { missing: path === "/api/legal" ? missing : [] };
  if (path === "/api/billing/checkout") return { url: "https://checkout.stripe.test/pay", session: "cs_1" };
  return billing;
} }) as never;
const draw = async (missing: object[] = []) => { asked.length = 0; render(<SheetHost><Text>Page</Text><PlanHost client={client(missing)} offline={false} signOut={() => {}} /></SheetHost>); await act(async () => {}); };

it("offers the plan that has what was missing, and pays in the browser", async () => {
  const open = jest.spyOn(Linking, "openURL").mockResolvedValue(undefined as never);
  await draw();
  act(() => upgrades.heard?.("mix"));
  expect(screen.getAllByText("Mixes that blend song into song").length).toBeTruthy();
  expect(screen.getByText(/14 days free, then \$99 a year/)).toBeTruthy();
  await act(async () => { fireEvent.press(screen.getByText("Try it free for 14 days")); });
  expect(asked.find(([path]) => path === "/api/billing/checkout")?.[1]).toMatchObject({ plan: "max", every: "year", app: true });
  expect(open).toHaveBeenCalledWith("https://checkout.stripe.test/pay");
});

it("names what a plugin brings in the plugin's words", async () => {
  await draw();
  act(() => upgrades.heard?.("sing"));
  expect(screen.getAllByText("Sing it yourself").length).toBeTruthy();
  expect(screen.getByText("With the words on screen.")).toBeTruthy();
});

it("goes on only after somebody agrees by hand", async () => {
  const pages = [{ kind: "terms", title: "Terms of service", version: 2, changed: true }];
  await draw(pages);
  expect(screen.getByRole("checkbox").props.accessibilityState.checked).toBe(false);
  fireEvent.press(screen.getByText("Agree and go on"));
  expect(asked.some(([path]) => path === "/api/legal/accept")).toBe(false);
  fireEvent.press(screen.getByRole("checkbox"));
  await act(async () => { fireEvent.press(screen.getByText("Agree and go on")); });
  expect(asked.find(([path]) => path === "/api/legal/accept")?.[1]).toEqual({ documents: pages, place: "app" });
  expect(screen.queryByText("Our terms have changed")).toBeNull();
});
