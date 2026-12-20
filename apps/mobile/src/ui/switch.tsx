import React from "react";
import { Platform, Switch as NativeSwitch, type SwitchProps } from "react-native";
import { colors as c, tint } from "./theme";

/** The phone's own switch. A browser, and so the Windows app, has none: there it is drawn in the theme's colours. */
export function Switch({ trackColor, ...props }: SwitchProps) {
  return <NativeSwitch {...props} trackColor={Platform.OS === "web" ? { false: tint(0.22), true: c.mint, ...trackColor } : trackColor}
    {...Platform.OS === "web" && { thumbColor: "#ffffff", activeThumbColor: c.ink }} />;
}
