import React, { useEffect, useState } from "react";
import { Animated, Easing, Pressable, StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import { useReduceMotion } from "../../hooks/useReduceMotion";
import { colors, styles as themed, tint } from "../../ui/theme";

const BARS = Array.from({ length: 12 }, (_, i) => ({ from: i * 16, to: (i % 2 ? 7 + (i - 1) / 2 : i / 2 - 1) * 16, voice: i % 2 === 0, turn: (i * 5 % 12) / 12 }));
const LOW = 0.2;

/** Each bar's height over one beat, every bar at its own moment of it. */
function height(beat: Animated.Value, turn: number) {
  const at = [0, 0.25, 0.5, 0.75, 1];
  return beat.interpolate({ inputRange: at, outputRange: at.map(now => LOW + (1 - LOW) * (0.5 + 0.5 * Math.sin(2 * Math.PI * (now + turn)))) });
}

/** The song waits here while its singer is taken apart: two colours, mixed, that part and meet again. */
export function SingWait({ go }: { go(): void }) {
  const still = useReduceMotion();
  // Small phones leave little room here: then first the explanation goes, then the title. The note under Sing says it too.
  const [room, setRoom] = useState(Infinity), short = room < 270, tiny = room < 150;
  const [{ part, beat, shown }] = useState(() => ({ part: new Animated.Value(0), beat: new Animated.Value(0), shown: new Animated.Value(0) }));
  useEffect(() => {
    Animated.timing(shown, { toValue: 1, duration: still ? 0 : 350, easing: Easing.out(Easing.cubic), useNativeDriver: true }).start();
    if (still) return part.setValue(1);
    const move = (toValue: number) => Animated.timing(part, { toValue, duration: 1450, easing: Easing.inOut(Easing.cubic), useNativeDriver: true });
    const parting = Animated.loop(Animated.sequence([Animated.delay(400), move(1), Animated.delay(800), move(0)]));
    const beating = Animated.loop(Animated.timing(beat, { toValue: 1, duration: 1300, easing: Easing.linear, useNativeDriver: true }));
    parting.start();
    beating.start();
    return () => { parting.stop(); beating.stop(); };
  }, [part, beat, shown, still]);
  return <Animated.View accessibilityLiveRegion="polite" onLayout={event => setRoom(event.nativeEvent.layout.height)} style={[w.page, { opacity: shown, transform: [{ translateY: shown.interpolate({ inputRange: [0, 1], outputRange: [18, 0] }) }] }]}>
    <View style={[w.bars, short && w.small]} importantForAccessibility="no-hide-descendants">
      {BARS.map(bar => <Animated.View key={bar.from} style={[w.bar, bar.voice && { backgroundColor: colors.mint }, { transform: [
        { translateX: part.interpolate({ inputRange: [0, 1], outputRange: [bar.from, bar.to] }) }, { scaleY: height(beat, bar.turn) }] }]} />)}
    </View>
    {!tiny && <Text style={w.title}>Separating the singer…</Text>}
    {!short && <Text style={w.text}>Your song carries on when it’s ready to sing.</Text>}
    <Pressable accessibilityRole="button" onPress={go} style={({ pressed }) => [w.button, short && { marginTop: 12 }, pressed && { transform: [{ scale: 0.96 }] }]}><Text style={w.label}>Play without waiting</Text></Pressable>
  </Animated.View>;
}

const w = themed(() => ({
  page: { flex: 1, alignItems: "center", justifyContent: "center", paddingHorizontal: 24, overflow: "hidden" },
  bars: { width: 16 * 12 - 8, height: 96, marginBottom: 30 },
  small: { transform: [{ scale: 0.4 }], marginTop: -30, marginBottom: -30 },
  bar: { position: "absolute", width: 8, height: 96, borderRadius: 4, backgroundColor: colors.strong },
  title: { color: colors.strong, fontSize: 24, fontWeight: "800", letterSpacing: -0.5 },
  text: { color: tint(0.7), fontSize: 14, fontWeight: "600", marginTop: 6, textAlign: "center" },
  button: { height: 46, borderRadius: 23, paddingHorizontal: 22, marginTop: 24, justifyContent: "center", backgroundColor: tint(0.16) },
  label: { color: colors.strong, fontSize: 15, fontWeight: "800" },
}));
