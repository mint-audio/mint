// A picture made of letters. They all have to be equally wide, so it keeps its own font in every theme.
import React from "react";
import { Platform, Text } from "react-native";

const MONO = Platform.select({ ios: "Menlo", android: "monospace", default: "ui-monospace, Menlo, Consolas, monospace" });

export const Letters = ({ size, color, children }: { size: number; color: string; children: string }) => <Text allowFontScaling={false} selectable={false} importantForAccessibility="no" accessibilityElementsHidden
  style={{ fontFamily: MONO, fontWeight: "700", fontSize: size, lineHeight: Math.round(size * 1.18), color, ...(Platform.OS === "web" ? { whiteSpace: "pre" } as object : {}) }}>{children}</Text>;
