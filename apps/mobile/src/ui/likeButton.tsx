import React, { useState } from "react";
import { Animated, Pressable, type StyleProp, type ViewStyle } from "react-native";
import * as Haptics from "expo-haptics";
import { Heart } from "./icons";
import { colors as c } from "./theme";

/** The light tap felt when liking something. */
export const likeTap = () => { void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light); };

/** The one heart, for songs, albums and stations: it pops when pressed. */
export function LikeButton({ on, label, onPress, size = 24, color = c.muted, disabled, style }: {
  on: boolean; label: string; onPress(): void; size?: number; /** When not liked. */ color?: string; disabled?: boolean; style?: StyleProp<ViewStyle>;
}) {
  const [scale] = useState(() => new Animated.Value(1));
  return <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={disabled} style={style} onPress={() => {
    likeTap();
    Animated.sequence([
      Animated.timing(scale, { toValue: on ? 0.8 : 1.35, duration: 90, useNativeDriver: true }),
      Animated.spring(scale, { toValue: 1, damping: 9, stiffness: 260, mass: 1, useNativeDriver: true }),
    ]).start();
    onPress();
  }}>
    <Animated.View style={{ transform: [{ scale }] }}><Heart size={size} color={on ? c.mint : color} fill={on ? c.mint : "transparent"} /></Animated.View>
  </Pressable>;
}
