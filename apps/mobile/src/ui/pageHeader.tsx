// The bar at the top of an artwork page. It starts as a back button alone; once the page's big title has
// scrolled away, the page's colours and its name fade in around the button.
import React, { createContext, useContext, useLayoutEffect, useState, type ReactNode } from "react";
import { Pressable, StyleSheet, useWindowDimensions, View, type LayoutChangeEvent, type NativeScrollEvent, type NativeSyntheticEvent } from "react-native";
import { ChevronLeft, Share } from "./icons";
import Animated, { Extrapolation, interpolate, useAnimatedStyle, useSharedValue, type SharedValue } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { isLight } from "@mint/client/theme";
import type { Route } from "../types";
import { Text } from "./text";
import { colors as c, styles as themed, worn } from "./theme";

export const HEADER = 54;
type Title = { text: string; /** Where the big title ends, from the top of the page. */ end: number };
export const PageHeaderContext = createContext<{ y: SharedValue<number>; set(title: Title | null): void } | null>(null);

/** What a page that has several in itself can do with its place in the app's history. */
export const PageMoves = createContext<{ /** Another of its own is open now, which is what sharing means and what is marked. */ turn(to: Pick<Route, "page" | "item">): void; /** Leaves a page that is gone. */ instead(next: Route): void } | null>(null);

/** Keeps the header's state for one page. */
export function usePageHeader() {
  const y = useSharedValue(0);
  const [title, set] = useState<Title | null>(null);
  const [page] = useState(() => ({ y, set }));
  return { page, title };
}

/** Give a page's big title this `onLayout`; its name then appears in the header once it has scrolled away. */
export function usePageTitle(text: string) {
  const page = useContext(PageHeaderContext);
  const [end, setEnd] = useState(260);
  useLayoutEffect(() => { page?.set({ text, end }); }, [page, text, end]);
  useLayoutEffect(() => () => { page?.set(null); if (page) page.y.value = 0; }, [page]);
  return (event: LayoutChangeEvent) => setEnd(event.nativeEvent.layout.y + event.nativeEvent.layout.height);
}

/** Spread on the page's vertical list so the header follows it. */
export function usePageScroll() {
  const page = useContext(PageHeaderContext);
  return page ? { scrollEventThrottle: 16, onScroll: (event: NativeSyntheticEvent<NativeScrollEvent>) => { page.y.value = event.nativeEvent.contentOffset.y; } } : {};
}

export function PageHeader({ y, title, back, share, background }: { /** Sends a link to what the page shows. */ share?: () => void; y: SharedValue<number>; title: Title | null; back(): void; /** The page's own colours. */ background: ReactNode }) {
  const { top } = useSafeAreaInsets(), { height } = useWindowDimensions();
  const gone = Math.max(1, (title?.end ?? 260) - top - HEADER);
  const bar = useAnimatedStyle(() => ({ opacity: interpolate(y.value, [gone - 48, gone], [0, 1], Extrapolation.CLAMP) }), [gone]);
  const name = useAnimatedStyle(() => ({
    opacity: interpolate(y.value, [gone - 12, gone + 16], [0, 1], Extrapolation.CLAMP),
    transform: [{ translateY: interpolate(y.value, [gone - 12, gone + 16], [10, 0], Extrapolation.CLAMP) }],
  }), [gone]);
  return <View pointerEvents="box-none" style={[styles.bar, { height: top + HEADER }]}>
    {title && <Animated.View pointerEvents="none" style={[StyleSheet.absoluteFill, styles.fill, bar]}>
      <View style={{ height }}>{background}</View><View style={styles.shade} />
    </Animated.View>}
    <View pointerEvents="box-none" style={[styles.row, { marginTop: top }]}>
      <BackButton onPress={back} />
      <Animated.View accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={[styles.place, share && { marginRight: 0 }, name]}><Text numberOfLines={1} style={styles.title}>{title?.text}</Text></Animated.View>
      {share && <GlassButton label={`Share ${title?.text}`} onPress={share}><Share size={19} color="#fff" strokeWidth={2.2} /></GlassButton>}
    </View>
  </View>;
}

/** A round glass button that reads on any artwork. */
function GlassButton({ label, onPress, children }: { label: string; onPress(): void; children: ReactNode }) {
  return <Pressable accessibilityRole="button" accessibilityLabel={label} onPress={onPress} hitSlop={10}
    style={({ pressed }) => [styles.back, pressed && { transform: [{ scale: 0.9 }], backgroundColor: "rgba(255,255,255,0.2)" }]}>
    {children}
  </Pressable>;
}

/** One back button for every page. */
export function BackButton({ onPress }: { onPress(): void }) {
  return <GlassButton label="Back" onPress={onPress}><ChevronLeft size={23} color="#fff" strokeWidth={2.4} style={{ marginLeft: -2 }} /></GlassButton>;
}

const styles = themed(() => ({
  bar: { position: "absolute", top: 0, left: 0, right: 0, zIndex: 10 },
  fill: { overflow: "hidden", backgroundColor: c.bg },
  shade: { ...StyleSheet.absoluteFillObject, borderBottomWidth: StyleSheet.hairlineWidth,
    ...(isLight(worn()) ? { borderBottomColor: c.line } : { backgroundColor: "rgba(12,14,16,0.22)", borderBottomColor: "rgba(255,255,255,0.1)" }) },
  row: { height: HEADER, flexDirection: "row", alignItems: "center", paddingHorizontal: 16, gap: 12 },
  place: { flex: 1, marginRight: 52 },
  title: { textAlign: "center", color: c.text, fontSize: 17, fontWeight: "800", letterSpacing: -0.2 },
  back: { width: 40, height: 40, borderRadius: 20, alignItems: "center", justifyContent: "center",
    backgroundColor: "rgba(12,14,16,0.42)", borderWidth: StyleSheet.hairlineWidth, borderColor: "rgba(255,255,255,0.2)" },
}));
