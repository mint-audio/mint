import React from "react";
import { StyleSheet } from "react-native";
import { act, render, screen } from "@testing-library/react-native";
import { THEMES, mintTheme } from "@mint/client/theme";
import { Path } from "react-native-svg";
import { HostOrb } from "../src/features/host/HostOrb";
import { Pencil } from "../src/ui/icons";
import { Text } from "../src/ui/text";
import { applyTheme, colors, styles, themeVersion } from "../src/ui/theme";

const table = styles(() => ({ card: { backgroundColor: colors.raised, borderRadius: 10, padding: 10 }, words: { color: colors.text, fontSize: 24, fontWeight: "800" } }));
afterEach(() => applyTheme(mintTheme));
const look = () => StyleSheet.flatten(screen.getByText("Hello").props.style);

it("changes every style, the type and the corners, and puts all of it back", () => {
  const before = JSON.stringify(table), blocks = THEMES.find(({ id }) => id === "blocks")!.theme;
  render(<Text style={table.words}>Hello</Text>);
  expect(look().fontFamily).toBeUndefined();
  const version = themeVersion();
  applyTheme(blocks);
  expect(themeVersion()).toBe(version + 1);
  expect(table.card).toMatchObject({ backgroundColor: blocks.colors.elevated, borderRadius: 0 });
  expect((table.card as { boxShadow?: string }).boxShadow).toContain("inset");
  screen.rerender(<Text style={table.words}>Hello</Text>);
  expect(look()).toMatchObject({ color: blocks.colors.text, fontFamily: "block-700" });
  applyTheme(mintTheme);
  expect(JSON.stringify(table)).toBe(before);
});

it("draws light themes with dark text everywhere", () => {
  applyTheme(THEMES.find(({ id }) => id === "press")!.theme);
  expect(colors.strong).toBe("#151310");
});

it("draws icons in the theme's weight, unless they bring their own", () => {
  applyTheme({ ...mintTheme, iconWeight: 3 });
  const weight = () => screen.UNSAFE_getAllByType(Path)[0]!.props.strokeWidth;
  render(<Pencil />);
  expect(weight()).toBe(3);
  screen.rerender(<Pencil strokeWidth={1} />);
  expect(weight()).toBe(1);
});

it("the ring of whoever hosts rests while nobody sees it", () => {
  jest.useFakeTimers();
  try {
    const ring = () => screen.UNSAFE_getAllByType(Path)[0]!.props.d;
    render(<HostOrb state="idle" size={120} still />);
    const before = ring();
    act(() => { jest.advanceTimersByTime(500); });
    expect(ring()).toBe(before);
    screen.rerender(<HostOrb state="idle" size={120} />);
    act(() => { jest.advanceTimersByTime(500); });
    expect(ring()).not.toBe(before);
  } finally { jest.useRealTimers(); }
});
