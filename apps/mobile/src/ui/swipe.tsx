// Rows swiped sideways: add to the queue, or take out of it.
import React, { useRef, useState, type ReactNode } from "react";
import { Animated, PanResponder, StyleSheet, View } from "react-native";
import * as Haptics from "expo-haptics";
import { styles as themed } from "./theme";

const back = (x: Animated.Value) => Animated.spring(x, { toValue: 0, damping: 24, stiffness: 280, mass: 1, useNativeDriver: true }).start();

/**
 * Swipe a row one way to act on it: right unless `left`. The icon slides in beside it. Long lists have one of these
 * for every song, so a row that isn't touched costs next to nothing: no gesture handler, and no icon until it moves.
 */
export function Swipe({ left = false, icon, color, onSwipe, children }: {
  left?: boolean; icon: ReactNode; color: string; onSwipe(): void; children: ReactNode;
}) {
  const [moving, setMoving] = useState(false);
  const latest = useRef({ onSwipe, width: 360 });
  latest.current.onSwipe = onSwipe;
  const [{ x, pan }] = useState(() => {
    const x = new Animated.Value(0), side = left ? -1 : 1;
    const act = () => { void Haptics.selectionAsync(); latest.current.onSwipe(); };
    const pan = PanResponder.create({
      // The left edge belongs to the phone's own "back" swipe.
      onMoveShouldSetPanResponder: (_, g) => g.dx * side > 14 && Math.abs(g.dx) > 1.5 * Math.abs(g.dy) && (left || g.moveX - g.dx > 28),
      onPanResponderTerminationRequest: () => false,
      onPanResponderGrant: () => setMoving(true),
      onPanResponderMove: (_, g) => {
        const way = Math.max(0, g.dx * side);
        x.setValue(side * (left ? way : Math.min(way, 88 + Math.max(0, way - 88) * 0.2)));
      },
      onPanResponderRelease: (_, g) => {
        const far = g.dx * side;
        if (far < 80 && !(far > 36 && g.vx * side > 0.7)) return back(x);
        if (!left) { back(x); act(); return; }
        Animated.timing(x, { toValue: -latest.current.width, duration: 160, useNativeDriver: true }).start(() => {
          act();
          // Comes back if the row is still there, because the change was refused.
          Animated.timing(x, { toValue: 0, delay: 900, duration: 300, useNativeDriver: true }).start();
        });
      },
      onPanResponderTerminate: () => back(x),
    });
    return { x, pan };
  });
  return <View {...pan.panHandlers} onLayout={left ? e => { latest.current.width = e.nativeEvent.layout.width; } : undefined} style={styles.swipe}>
    <Animated.View style={{ transform: [{ translateX: x }] }}>
      {moving && <View pointerEvents="none" style={[styles.behind, left ? styles.after : styles.before, { backgroundColor: color }]}>{icon}</View>}
      {children}
    </Animated.View>
  </View>;
}

const styles = themed(() => ({
  swipe: { overflow: "hidden" },
  behind: { position: "absolute", top: 0, bottom: 0, width: "100%", justifyContent: "center", paddingHorizontal: 18, borderRadius: 12 },
  before: { right: "100%", alignItems: "flex-end" },
  after: { left: "100%", alignItems: "flex-start" },
}));
