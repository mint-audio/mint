import { Image } from "expo-image";
import { LinearGradient } from "expo-linear-gradient";
import React, { useEffect, useState } from "react";
import { StyleSheet, View } from "react-native";
import type { FeatureIcon } from "@mint/client/feature-icons";
import type { FeatureColors } from "@mint/client/feature-ui";
import { pictureAgain } from "@mint/client/picture";
import { featureStyles } from "../../ui/cards";
import { coverUrl, skin } from "../../ui/looks";
import { colors as c, styles as themed, worn } from "../../ui/theme";
import { FeatureGlyph } from "./icons";

/** Drawn over a feature's own colours, as on the cards that lead Home. */
export const onColors = () => skin() ? c.ink : StyleSheet.flatten(featureStyles.title).color as string;

/** A picture in its own shape, worn as the theme wears covers. */
export function FeaturePicture({ uri, alt, ratio }: { uri: string; alt: string; ratio: number }) {
  const shown = coverUrl(uri), [failed, setFailed] = useState({ uri: "", times: 0, waiting: false }), missing = failed.waiting && failed.uri === shown;
  useEffect(() => {
    const wait = missing ? pictureAgain(uri, failed.times) : null;
    if (wait === null) return;
    const timer = setTimeout(() => setFailed(old => ({ ...old, waiting: false })), wait);
    return () => clearTimeout(timer);
  }, [uri, missing, failed.times]);
  return <View accessible={!!alt} accessibilityRole="image" accessibilityLabel={alt} style={[p.picture, { aspectRatio: ratio }]}>
    {!missing && <Image source={shown} recyclingKey={shown} contentFit="cover" transition={160} cachePolicy="memory-disk" style={StyleSheet.absoluteFill} onError={() => setFailed(old => ({ uri: shown, times: old.uri === shown ? old.times + 1 : 1, waiting: true }))} />}
  </View>;
}

/** Stands where a cover would be, in the feature's own colours. */
export function FeatureSleeve({ icon, colors, size, round, radius = 8 }: { icon: FeatureIcon; colors: FeatureColors; size: number; round?: boolean; radius?: number }) {
  return <LinearGradient colors={skin() ? [c.mint, c.mint] : colors} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={{ width: size, height: size, borderRadius: round ? size / 2 : radius * worn().roundness, alignItems: "center", justifyContent: "center" }}>
    <FeatureGlyph icon={icon} size={Math.round(size * 0.4)} color={onColors()} /></LinearGradient>;
}
const p = themed(() => ({ picture: { width: "100%", borderRadius: 16, overflow: "hidden", backgroundColor: c.elevated } }));
