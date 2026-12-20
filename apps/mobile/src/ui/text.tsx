// Text in the theme's own type. With Mint's own look this is React Native's Text, untouched.
import React from "react";
import { StyleSheet, Text as NativeText, TextInput as NativeInput, type TextInputProps, type TextProps, type TextStyle } from "react-native";
import { FONTS, type FontId } from "@mint/client/theme";
import { worn } from "./theme";

/** Android only finds the weights a font really has, so each is its own family. */
const heavy = (weight: TextStyle["fontWeight"]) => weight === "bold" || Number(weight) >= 600;
export const fontFamily = (id: FontId, bold: boolean) => `${id}-${bold && !FONTS.find(font => font.id === id)?.single ? 700 : 400}`;

function typed(style: TextProps["style"], title: boolean): TextProps["style"] {
  const theme = worn(), flat = StyleSheet.flatten(style) ?? {}, size = flat.fontSize ?? 0;
  const font = (title || size >= 20) && theme.heading !== "usual" ? theme.heading : theme.font;
  const next: TextStyle = { ...flat };
  if (font !== "usual") { next.fontFamily = fontFamily(font, heavy(flat.fontWeight)); next.fontWeight = "normal"; delete next.letterSpacing; }
  if (theme.textSize !== 1 && size) { next.fontSize = size * theme.textSize; if (flat.lineHeight) next.lineHeight = flat.lineHeight * theme.textSize; }
  return next;
}
const plain = () => { const { font, heading, textSize } = worn(); return font === "usual" && heading === "usual" && textSize === 1; };

export const Text = React.forwardRef<NativeText, TextProps>(function Text(props, ref) {
  return <NativeText ref={ref} {...props} style={plain() ? props.style : typed(props.style, props.accessibilityRole === "header")} />;
});
export type Text = NativeText;
export const TextInput = React.forwardRef<NativeInput, TextInputProps>(function TextInput(props, ref) {
  return <NativeInput ref={ref} {...props} style={plain() ? props.style : typed(props.style, false)} />;
});
export type TextInput = NativeInput;
