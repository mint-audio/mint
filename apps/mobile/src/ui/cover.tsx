// Mint's generated cover art. The drawing comes from the shared client package, so web and mobile match.
import React from "react";
import { StyleSheet, View } from "react-native";
import { Text } from "./text";
import { Image } from "expo-image";
import Svg, { Circle, Path } from "react-native-svg";
import { COVER_PATTERN_OPACITY, coverShapes, coverTitleScale, type Cover } from "@mint/client/stations";
import { styles as themed, worn } from "./theme";

export function MintCover({ cover: made, size, radius = 8 }: { cover: Cover; size: number; radius?: number }) {
  const { colors, layout } = worn();
  // Themes that redraw covers in their own colours do it to these too.
  const cover = layout.covers === "dither" || layout.covers === "tone" ? { ...made, paper: colors.elevated, ink: colors.text, accent: colors.line } : made;
  const paint = (name?: "accent" | "paper") => name ? cover[name] || cover.paper : "none";
  const text = size * coverTitleScale(cover.title);
  return <View accessible={false} style={{ width: size, height: size, borderRadius: radius * worn().roundness, overflow: "hidden", backgroundColor: cover.paper }}>
    {!!cover.photo && <Image source={cover.photo} contentFit="cover" style={[StyleSheet.absoluteFill, { opacity: 0.3 }]} />}
    <Svg viewBox="0 0 300 300" width={size} height={size} style={[StyleSheet.absoluteFill, { opacity: COVER_PATTERN_OPACITY }]}>
      {coverShapes(cover.pattern).map((shape, key) => "d" in shape
        ? <Path key={key} d={shape.d} fill={paint(shape.fill)} stroke={paint(shape.stroke)} strokeWidth={shape.width} opacity={shape.opacity} />
        : <Circle key={key} cx={shape.cx} cy={shape.cy} r={shape.r} fill={paint(shape.fill)} stroke={paint(shape.stroke)} strokeWidth={shape.width} opacity={shape.opacity} />)}
    </Svg>
    <Text allowFontScaling={false} style={{ position: "absolute", top: size * 0.08, left: size * 0.09, right: size * 0.05, color: cover.ink,
      fontSize: text, lineHeight: text * 1.04, fontWeight: "900", letterSpacing: -text * 0.035 }}>{cover.title}</Text>
    {/* A cover this small is a thumbnail: the title is all that stays readable. */}
    {size > 80 && <View style={[styles.credit, { left: size * 0.09, right: size * 0.09, bottom: size * 0.08 }]}>
      <Text allowFontScaling={false} style={{ color: cover.ink, fontSize: size * 0.077, fontWeight: "800" }}>mint</Text>
      <Text allowFontScaling={false} numberOfLines={1} style={{ flexShrink: 1, color: cover.ink, fontSize: size * 0.055, fontWeight: "700" }}>{cover.caption}</Text>
    </View>}
  </View>;
}

const styles = themed(() => ({
  credit: { position: "absolute", flexDirection: "row", alignItems: "flex-end", justifyContent: "space-between", gap: 8 },
}));
