import React, { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { Animated, BackHandler, Easing, PanResponder, Pressable, ScrollView, StyleSheet, useWindowDimensions, View } from "react-native";
import { Text } from "./text";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useWide } from "../hooks/useRoom";
import { useReduceMotion } from "../hooks/useReduceMotion";
import { colors, styles as themed, tint } from "./theme";

type Render = (close: () => void) => ReactNode;
const Host = createContext<(render: Render | null) => void>(() => {});

/** Draws the open sheet above everything (tabs, mini player, Now Playing). One sheet at a time. */
export function SheetHost({ children }: { children: ReactNode }) {
  const [render, setRender] = useState<Render>();
  const open = useCallback((next: Render | null) => setRender(() => next ?? undefined), []);
  // The same at every redraw, so that effects in a sheet don't start over.
  const close = useCallback(() => setRender(undefined), []);
  return <Host.Provider value={open}>
    <View style={{ flex: 1 }}>
      {children}
      {render?.(close)}
    </View>
  </Host.Provider>;
}

/** `open(close => <Sheet close={close}>…</Sheet>)`, or `open(null)` to close. */
export const useSheet = () => useContext(Host);

/**
 * The one bottom sheet: dimmed backdrop, slides up, drag the handle (or tap outside) to close.
 * With Reduce Motion on it fades in place.
 * `scroll={false}` when the content brings its own list.
 */
export function Sheet({ close, title, header, children, scroll = true, tall = false }: {
  close(): void; title?: string; header?: ReactNode; children: ReactNode; scroll?: boolean; tall?: boolean;
}) {
  const insets = useSafeAreaInsets();
  const { height } = useWindowDimensions();
  const wide = useWide(), still = useReduceMotion() || wide;
  const y = useRef(new Animated.Value(still ? 0 : height)).current;
  const fade = useRef(new Animated.Value(0)).current;
  useEffect(() => {
    Animated.parallel([
      Animated.timing(fade, { toValue: 1, duration: 220, useNativeDriver: true }),
      ...still ? [] : [Animated.spring(y, { toValue: 0, damping: 22, stiffness: 220, mass: 0.9, useNativeDriver: true })],
    ]).start();
  }, [fade, y]);
  const dismiss = () => Animated.parallel([
    Animated.timing(fade, { toValue: 0, duration: 180, useNativeDriver: true }),
    ...still ? [] : [Animated.timing(y, { toValue: height, duration: 220, easing: Easing.in(Easing.cubic), useNativeDriver: true })],
  ]).start(close);
  const drag = useRef(PanResponder.create({
    onMoveShouldSetPanResponder: (_, g) => g.dy > 6 && Math.abs(g.dy) > Math.abs(g.dx),
    onPanResponderMove: (_, g) => y.setValue(Math.max(0, g.dy)),
    onPanResponderRelease: (_, g) => g.dy > 120 || g.vy > 1.2 ? dismiss()
      : still ? y.setValue(0) : Animated.spring(y, { toValue: 0, damping: 20, stiffness: 240, useNativeDriver: true }).start(),
  })).current;
  const body = scroll ? <ScrollView bounces={false} keyboardShouldPersistTaps="handled" automaticallyAdjustKeyboardInsets contentContainerStyle={{ paddingBottom: 8 }}>{children}</ScrollView>
    : <View style={{ flex: 1 }}>{children}</View>;
  useEffect(() => {
    const sub = BackHandler.addEventListener("hardwareBackPress", () => { dismiss(); return true; });
    return () => sub.remove();
  });
  return <View style={sheetStyles.overlay}>
    <Animated.View style={[sheetStyles.scrim, { opacity: fade }]}>
      <Pressable accessibilityLabel="Close" style={StyleSheet.absoluteFill} onPress={dismiss} />
    </Animated.View>
    <View pointerEvents="box-none" style={[sheetStyles.root, wide && { justifyContent: "center" }]}>
      <Animated.View style={[sheetStyles.sheet, tall && { height: height * 0.86 }, wide && sheetStyles.box, still && { opacity: fade }, { paddingBottom: insets.bottom + 8, transform: [{ translateY: y }] }]}>
        <View {...!wide && drag.panHandlers} style={sheetStyles.grab}>
          {wide ? <View style={{ height: 6 }} /> : <View style={sheetStyles.handle} />}
          {!!title && <Text accessibilityRole="header" style={sheetStyles.title}>{title}</Text>}
          {header}
        </View>
        {body}
      </Animated.View>
    </View>
  </View>;
}

/** A tappable sheet row: icon, label, optional detail and trailing element. */
export function SheetRow({ icon, label, detail, onPress, active, trailing, disabled }: {
  icon: ReactNode; label: string; detail?: string; onPress?(): void; active?: boolean; trailing?: ReactNode; disabled?: boolean;
}) {
  return <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={disabled || !onPress} onPress={onPress}
    style={({ pressed }) => [sheetStyles.row, pressed && sheetStyles.pressed, disabled && { opacity: 0.45 }]}>
    {icon}
    <View style={{ flex: 1, minWidth: 0 }}>
      <Text numberOfLines={1} style={[sheetStyles.rowText, active && { color: colors.mint }]}>{label}</Text>
      {!!detail && <Text numberOfLines={1} style={[sheetStyles.rowDetail, active && { color: colors.mint }]}>{detail}</Text>}
    </View>
    {trailing}
  </Pressable>;
}

export const sheetStyles = themed(() => ({
  overlay: { ...StyleSheet.absoluteFillObject, zIndex: 1000, elevation: 1000 },
  scrim: { ...StyleSheet.absoluteFillObject, backgroundColor: "rgba(0,0,0,0.6)" },
  root: { ...StyleSheet.absoluteFillObject, justifyContent: "flex-end", alignItems: "stretch" },
  sheet: { maxHeight: "92%", width: "100%", maxWidth: 640, alignSelf: "center", backgroundColor: colors.sheet,
    borderTopLeftRadius: 24, borderTopRightRadius: 24, overflow: "hidden" },
  /** In a wide window it is a box in the middle instead. */
  box: { maxWidth: 520, maxHeight: "84%", borderRadius: 20, borderWidth: StyleSheet.hairlineWidth, borderColor: tint(0.14) },
  grab: { paddingTop: 8, paddingBottom: 8 },
  handle: { alignSelf: "center", width: 36, height: 5, borderRadius: 3, backgroundColor: tint(0.3), marginBottom: 8 },
  title: { color: colors.strong, fontSize: 18, fontWeight: "800", textAlign: "center", paddingVertical: 6 },
  row: { flexDirection: "row", alignItems: "center", gap: 16, minHeight: 56, paddingHorizontal: 20, paddingVertical: 8 },
  pressed: { backgroundColor: tint(0.08) },
  rowText: { color: colors.strong, fontSize: 16, fontWeight: "600" },
  rowDetail: { color: tint(0.6), fontSize: 13, marginTop: 2 },
  trackHead: { flexDirection: "row", alignItems: "center", gap: 14, paddingHorizontal: 20, paddingBottom: 8,
    borderBottomWidth: StyleSheet.hairlineWidth, borderBottomColor: tint(0.12) },
  trackTitle: { color: colors.strong, fontSize: 16, fontWeight: "700" },
  trackArtist: { color: tint(0.65), fontSize: 14, marginTop: 2 },
}));
