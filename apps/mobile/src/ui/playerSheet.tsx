// Now Playing as one surface that follows the finger, as Spotify and the web do: drag the mini player up
// and the player rises under it; drag the player down and it falls with it; let go and it springs on with
// the flick's speed. Everything runs on the UI thread (Reanimated + Gesture Handler), so it stays smooth
// while JS is busy with playback.
import React, { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { Platform, BackHandler, StyleSheet, useWindowDimensions, type ViewProps } from "react-native";
import { Gesture, GestureDetector, type PanGesture } from "react-native-gesture-handler";
import Animated, { Extrapolation, interpolate, runOnJS, useAnimatedStyle, useSharedValue, withSpring, withTiming,
  type SharedValue } from "react-native-reanimated";
import type { PlayerSection } from "../features/player/panels";

type Api = {
  /** Sheet offset: 0 open, `height` closed. */
  y: SharedValue<number>;
  height: number;
  open(section?: PlayerSection): void;
  close(): void;
  section?: PlayerSection;
  /** When the mini player was last dragged, so the release isn't also taken as a tap. */
  dragged: SharedValue<number>;
  /** Its content is drawn, out of sight until it opens. */
  mounted: boolean;
  visible: boolean;
  /** Mini player: up opens following the finger, sideways calls skip. */
  miniGesture(skip: (forward: boolean) => void, shift: SharedValue<number>): PanGesture;
  /** Player areas: down closes following the finger. */
  sheetGesture(): PanGesture;
};

const Ctx = createContext<Api | null>(null);
export const usePlayerSheet = () => useContext(Ctx)!;

// Gesture callbacks run on the UI thread, where calling a function without the "worklet" directive closes
// the app. tests/worklets.test.mjs checks every one.

// Snappy and settled, no bounce past the edges.
function spring(velocity: number) {
  "worklet";
  return { velocity, damping: 32, stiffness: 320, mass: 0.9, overshootClamping: true };
}

/** Where the player rests after a drag: the nearer end, unless it was flicked. */
function restsOpen(y: number, height: number, velocity: number) {
  "worklet";
  return Math.abs(velocity) > 700 ? velocity < 0 : y < height / 2;
}

export function PlayerSheetProvider({ children }: { children: ReactNode }) {
  const { height } = useWindowDimensions();
  const y = useSharedValue(height);
  const start = useSharedValue(0);
  const axis = useSharedValue(0); // 0 undecided, 1 vertical, 2 horizontal
  const dragged = useSharedValue(0);
  const [visible, setVisible] = useState(false);
  const [mounted, setMounted] = useState(false);
  const [section, setSection] = useState<PlayerSection>();
  const show = useCallback(() => { setMounted(true); setVisible(true); }, []);
  // Drawn out of sight soon after the start, so the first open doesn't wait for it.
  useEffect(() => {
    const timer = setTimeout(() => setMounted(true), 2500);
    return () => clearTimeout(timer);
  }, []);
  const hide = useCallback(() => { setVisible(false); setSection(undefined); }, []);

  // Keep the closed sheet off screen when the window changes (rotation, split screen).
  useEffect(() => { if (!visible) y.value = height; }, [height, visible, y]);

  const settle = useCallback((open: boolean, velocity: number) => {
    "worklet";
    y.value = withSpring(open ? 0 : height, spring(velocity), done => {
      if (done && !open) runOnJS(hide)();
    });
  }, [height, hide, y]);

  const open = useCallback((next?: PlayerSection) => {
    // Already drawn out of sight, it rises at once. The first time, its first frame comes before the move.
    const rise = () => { y.value = withSpring(0, spring(0)); };
    if (mounted) rise(); else requestAnimationFrame(rise);
    setSection(next);
    show();
  }, [show, y, mounted]);
  const close = useCallback(() => {
    y.value = withTiming(height, { duration: 260 }, done => { if (done) runOnJS(hide)(); });
  }, [height, hide, y]);

  useEffect(() => {
    if (!visible) return;
    const sub = BackHandler.addEventListener("hardwareBackPress", () => { close(); return true; });
    return () => sub.remove();
  }, [visible, close]);

  const sheetGesture = useCallback(() => Gesture.Pan()
    .activeOffsetY(10).failOffsetX([-18, 18])
    .onStart(e => { start.value = y.value - e.translationY; })
    .onUpdate(e => { y.value = Math.max(0, start.value + e.translationY); })
    .onEnd(e => {
      settle(restsOpen(y.value, height, e.velocityY), e.velocityY);
    }), [height, settle, start, y]);

  const miniGesture = useCallback((skip: (forward: boolean) => void, shift: SharedValue<number>) => Gesture.Pan()
    .activeOffsetY([-10, 10]).activeOffsetX([-12, 12])
    .onStart(() => { axis.value = 0; })
    .onUpdate(e => {
      dragged.value = Date.now();
      // Translation restarts at 0 on activation, so the first real movement picks the direction.
      if (axis.value === 0) {
        if (!e.translationX && !e.translationY) return;
        axis.value = Math.abs(e.translationY) > Math.abs(e.translationX) ? 1 : 2;
        start.value = y.value;
        if (axis.value === 1) runOnJS(show)();
      }
      if (axis.value === 1) y.value = Math.min(height, Math.max(0, start.value + e.translationY));
      else shift.value = e.translationX;
    })
    .onEnd(e => {
      dragged.value = Date.now();
      if (axis.value === 1) {
        settle(restsOpen(y.value, height, e.velocityY), e.velocityY);
      } else if (axis.value === 2 && (Math.abs(e.translationX) > 70 || Math.abs(e.velocityX) > 600)) {
        const forward = e.translationX < 0;
        shift.value = withTiming(forward ? -320 : 320, { duration: 140 }, () => {
          runOnJS(skip)(forward);
          shift.value = forward ? 160 : -160;
          shift.value = withSpring(0, { damping: 22, stiffness: 260 });
        });
      } else shift.value = withSpring(0, { damping: 22, stiffness: 260 });
      axis.value = 0;
    }), [axis, dragged, height, settle, show, start, y]);

  const api = useMemo<Api>(() => ({ y, height, open, close, section, dragged, mounted, visible, miniGesture, sheetGesture }),
    [y, height, open, close, section, dragged, mounted, visible, miniGesture, sheetGesture]);
  return <Ctx.Provider value={api}>{children}</Ctx.Provider>;
}

/** The sliding layer; place it after the navigator so it covers tabs and the mini player. */
export function PlayerLayer({ children }: { children: ReactNode }) {
  const { y, height, mounted, visible } = usePlayerSheet();
  const style = useAnimatedStyle(() => ({
    transform: [{ translateY: y.value }],
    borderTopLeftRadius: interpolate(y.value, [0, 40], [0, 22], Extrapolation.CLAMP),
    borderTopRightRadius: interpolate(y.value, [0, 40], [0, 22], Extrapolation.CLAMP),
  }));
  if (!mounted) return null;
  return <Animated.View pointerEvents={visible ? "auto" : "none"} accessibilityElementsHidden={!visible}
    importantForAccessibility={visible ? "auto" : "no-hide-descendants"}
    style={[StyleSheet.absoluteFill, { height, zIndex: 50, overflow: "hidden" }, style, // Out of sight, the Tab key would still reach it.
      Platform.OS === "web" && !visible && { visibility: "hidden" } as object]}>
    {children}
  </Animated.View>;
}

/** A part of the player you can pull down to close it (header, artwork, title). */
export function DragArea({ children, style, onLayout }: Pick<ViewProps, "children" | "style" | "onLayout">) {
  const { sheetGesture } = usePlayerSheet();
  const gesture = useMemo(() => sheetGesture(), [sheetGesture]);
  return <GestureDetector gesture={gesture}><Animated.View style={style} onLayout={onLayout}>{children}</Animated.View></GestureDetector>;
}

/** Fades the mini player out as the player rises over it. */
export function useMiniFade() {
  const { y, height } = usePlayerSheet();
  return useAnimatedStyle(() => ({ opacity: interpolate(y.value, [height * 0.55, height], [0, 1], Extrapolation.CLAMP) }));
}
