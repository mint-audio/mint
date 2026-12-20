import React from "react";
import { fireEvent, render, screen } from "@testing-library/react-native";
import { SeekControl } from "../src/ui/player";
import { Account } from "../src/screens/SettingsScreen";
import { SheetHost } from "../src/ui/sheets";
import { LookProvider } from "../src/hooks/useLook";
import { SoundSheet } from "../src/features/player/SoundSheet";
import { LiveContext } from "../src/navigation/live";
import { eqPresets } from "@mint/client/playback";
import { SOUND } from "@mint/client/sound";
import type { ScreenProps } from "../src/types";
import type { NativePlayer } from "../src/features/player/engine";

jest.mock("expo", () => ({ isRunningInExpoGo: () => false }));
jest.mock("expo-audio", () => ({ AudioModule: { AudioPlayer: { prototype: { setMintDsp() {} } } } }));
jest.mock("expo-image", () => ({ Image: "Image" }));
jest.mock("expo-linear-gradient", () => ({ LinearGradient: "Gradient" }));
jest.mock("@react-native-community/slider", () => "Slider");
jest.mock("react-native-safe-area-context", () => require("react-native-safe-area-context/jest/mock").default);
jest.mock("../src/ui/playerSheet", () => ({}));
jest.mock("../src/services/client", () => ({ DATA_SAVER: "dataSaver" }));
jest.mock("expo-file-system", () => ({ Directory: {} }));
jest.mock("@expo/vector-icons/Ionicons", () => ({ __esModule: true, default: "Icon" }));
jest.mock("../src/features/social/profile", () => ({ Profile: () => null }));
jest.mock("../src/features/settings/update", () => ({ UpdateRow: () => null }));

const tone = { enabled: false, preamp: 0, bands: Array(10).fill(0), compressor: false, loudnessContour: false, mono: false, limiter: true };
const player = (fields: object) => ({ position: 0, duration: 200, playing: true, loading: false, volume: 100, speed: 1, fadeMode: "off", crossfade: 5, albumSafe: true,
  normalize: false, normalizeMode: "auto", targetLufs: -16, shuffleMode: "spread", history: true, tone,
  seek: jest.fn(), configure: jest.fn(), ...fields }) as unknown as NativePlayer;

/** Settings with the player bar under it, as the app wraps them. */
function app(p: NativePlayer, saved: Record<string, unknown> = {}) {
  const client = { read: (name: string) => saved[name], write: (name: string, value: unknown) => { saved[name] = value; }, request: async () => ({}) };
  const shape = { bands: [{ from: 0, to: 0.5, color: "#fff" }, { from: 0.5, to: 1, color: "#000" }], jump: { label: "Chorus" as const, starts: [20, 120] }, beats: [] };
  const props = { client, player: p, offline: false } as unknown as ScreenProps;
  return <LiveContext.Provider value={{ player: p } as never}><LookProvider client={client as never}><SheetHost>
    <Account {...props} /><SeekControl p={p} shape={shape} />
  </SheetHost></LookProvider></LiveContext.Provider>;
}

test("the player bar is plain until Settings → Look turns on the Chorus button, which is remembered", () => {
  const p = player({ position: 30 }), saved = {};
  const view = render(app(p, saved));
  expect(screen.queryByLabelText("Skip to the chorus")).toBeNull();
  fireEvent.press(screen.getByText("Look"));
  fireEvent.press(screen.getByText("Chorus button"));
  fireEvent.press(screen.getByLabelText("Skip to the chorus"));
  expect(p.seek).toHaveBeenCalledWith(120);
  view.unmount();
  render(app(p, saved));
  expect(screen.getByLabelText("Skip to the chorus")).toBeTruthy();
});

test("Settings opens Sound, and waits while the music plays on another device", () => {
  const view = render(app(player({})));
  fireEvent.press(screen.getByText("Sound"));
  expect(screen.getByText("Equalizer")).toBeTruthy();
  view.unmount();
  render(app(player({ device: { id: "tv", name: "TV" } })));
  fireEvent.press(screen.getByText("Sound"));
  expect(screen.queryByText("Equalizer")).toBeNull();
});

test("the sound sheet follows the player while open and names the headphones it is remembered for", () => {
  const p = player({}), sheet = <SoundSheet close={() => {}} />;
  const live = (now: NativePlayer) => <LiveContext.Provider value={{ player: now } as never}>{sheet}</LiveContext.Provider>;
  const view = render(live(p));
  expect(screen.queryByText(/Mint remembers/)).toBeNull();
  const warm = { ...tone, enabled: true, bands: eqPresets.Warm! };
  fireEvent.press(screen.getByText("Warm"));
  expect(p.configure).toHaveBeenCalledWith({ tone: warm });
  view.rerender(live(player({ tone: warm, output: { id: "wireless:Buds", name: "Buds" } })));
  expect(screen.getByText("Mint remembers this sound for Buds.")).toBeTruthy();
  expect(screen.getAllByText("Warm")).toHaveLength(2);
});

test("the sound sheet has every setting of the shared list, as the browser does", () => {
  const p = player({ fadeMode: "smart", normalize: true, tone: { ...tone, enabled: true } });
  render(<LiveContext.Provider value={{ player: p } as never}><SoundSheet close={() => {}} /></LiveContext.Provider>);
  fireEvent.press(screen.getByText("Advanced"));
  for (const { title } of Object.values(SOUND)) expect(screen.getAllByText(new RegExp(`^${title}( ·|$)`)).length).toBeGreaterThan(0);
});

test("equalizer bands move one at a time, loudness choices apply, and reset brings the usual sound back", () => {
  const p = player({ normalize: true });
  render(<LiveContext.Provider value={{ player: p } as never}><SoundSheet close={() => {}} /></LiveContext.Provider>);
  fireEvent(screen.getByLabelText("62 Hz", { includeHiddenElements: true }), "accessibilityAction", { nativeEvent: { actionName: "increment" } });
  expect(p.configure).toHaveBeenLastCalledWith({ tone: { ...tone, enabled: true, bands: [0, 1, ...Array(8).fill(0)] } });
  fireEvent.press(screen.getByText("Advanced"));
  fireEvent.press(screen.getByLabelText("Volume level: Quiet"));
  expect(p.configure).toHaveBeenLastCalledWith({ targetLufs: -19 });
  fireEvent.press(screen.getByText("Reset sound"));
  expect(p.configure).toHaveBeenLastCalledWith(expect.objectContaining({ speed: 1, normalize: false, fadeMode: "off" }));
});
