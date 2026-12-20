// A theme's own background: its page colour, up to three glows and a texture that repeats.
import React, { useId } from "react";
import { StyleSheet, useWindowDimensions, View } from "react-native";
import { SvgXml } from "react-native-svg";
import { tile, type Theme } from "@mint/client/theme";

const PLACES = [[0.12, 0.08], [0.85, 0.35], [0.4, 1]] as const;

export const Backdrop = React.memo(function Backdrop({ theme, scale = 1 }: { theme: Theme; scale?: number }) {
  const { width, height } = useWindowDimensions();
  const id = useId().replace(/\W/g, ""), texture = tile(theme);
  const w = Math.ceil(width), h = Math.ceil(height);
  const glows = theme.glow.map((color, at) => `<radialGradient id="g${at}${id}" gradientUnits="userSpaceOnUse" cx="${PLACES[at]![0] * w}" cy="${PLACES[at]![1] * h}" r="${h * 0.55}">
    <stop offset="0" stop-color="${color}" stop-opacity="0.7"/><stop offset="1" stop-color="${color}" stop-opacity="0"/></radialGradient>`).join("");
  const size = texture && texture.size * scale;
  const xml = `<svg width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" xmlns="http://www.w3.org/2000/svg"><defs>${glows}${
    texture ? `<pattern id="t${id}" patternUnits="userSpaceOnUse" width="${size}" height="${size}" viewBox="0 0 ${texture.size} ${texture.size}">${texture.body}</pattern>` : ""}</defs>${
    texture ? `<rect width="${w}" height="${h}" fill="url(#t${id})"/>` : ""}${theme.glow.map((_, at) => `<rect width="${w}" height="${h}" fill="url(#g${at}${id})"/>`).join("")}</svg>`;
  return <View pointerEvents="none" renderToHardwareTextureAndroid style={[StyleSheet.absoluteFill, { overflow: "hidden", backgroundColor: theme.colors.surface }]}>
    {(!!texture || glows !== "") && <SvgXml xml={xml} width={w} height={h} />}
  </View>;
});
