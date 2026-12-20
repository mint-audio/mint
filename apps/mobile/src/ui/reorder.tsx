// Songs that move under the finger: lists reordered by a drag handle.
import React, { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactElement, type ReactNode } from "react";
import { FlatList, Platform, StyleSheet, View, type StyleProp, type ViewProps, type ViewStyle } from "react-native";
import { GripVertical } from "./icons";
import * as Haptics from "expo-haptics";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import Animated, { measure, runOnJS, scrollTo, useAnimatedRef, useAnimatedScrollHandler, useAnimatedStyle, useFrameCallback,
  useSharedValue, withTiming, type SharedValue } from "react-native-reanimated";
import { heldOrder, moved } from "@mint/client/reorder";
import { colors as c, styles as themed } from "./theme";

const EDGE = 72;
// Reanimated's own FlatList doesn't take a CellRendererComponent.
const List = Animated.createAnimatedComponent(FlatList);
type Drag = {
  /** The lifted row, or -1. */ from: SharedValue<number>;
  /** Where it would land. */ to: SharedValue<number>;
  /** How far it is from its own place. */ shift: SharedValue<number>;
  row: number;
  finger: SharedValue<number>; pulled: SharedValue<number>; scroll: SharedValue<number>; began: SharedValue<number>; settling: SharedValue<boolean>;
  /** Tells JS that a row was picked up or put down. */ lift(on: boolean): void;
  finish(from: number, to: number): void; move(from: number, to: number): void;
};
const Ctx = createContext<Drag | null>(null);

/** A cell slides aside for the lifted row, and the lifted one draws above the rest. */
function Cell({ index, style, children, onLayout }: ViewProps & { index: number }) {
  const { from, to, shift, row } = useContext(Ctx)!;
  const slide = useAnimatedStyle(() => {
    const a = from.value, b = to.value;
    if (a < 0) return { zIndex: 0, backgroundColor: "transparent", transform: [{ translateY: 0 }] };
    if (index === a) return { zIndex: 10, backgroundColor: c.raised, transform: [{ translateY: shift.value }] };
    const by = index > a && index <= b ? -row : index < a && index >= b ? row : 0;
    return { zIndex: 0, backgroundColor: "transparent", transform: [{ translateY: withTiming(by, { duration: 160 }) }] };
  }, [index, row]);
  return <Animated.View onLayout={onLayout} style={[style, styles.cell, slide]}>{children}</Animated.View>;
}

/** The grip at the end of a row in a ReorderList. Screen readers get "up" and "down" instead of dragging. */
export function DragHandle({ index, label }: { index: number; label: string }) {
  const { from, to, shift, row, finger, pulled, scroll, began, settling, lift, finish, move } = useContext(Ctx)!;
  const gesture = useMemo(() => Gesture.Pan().minDistance(1).shouldCancelWhenOutside(false)
    .onStart(e => {
      if (from.value >= 0) return;
      finger.value = e.absoluteY;
      pulled.value = 0;
      began.value = scroll.value;
      shift.value = 0;
      to.value = index;
      from.value = index;
      runOnJS(lift)(true);
    })
    .onUpdate(e => { finger.value = e.absoluteY; pulled.value = e.translationY; })
    .onFinalize((_e, done) => {
      if (from.value !== index || settling.value) return;
      const a = index, b = done ? to.value : index;
      settling.value = true;
      to.value = b;
      runOnJS(lift)(false);
      shift.value = withTiming((b - a) * row, { duration: 140 }, () => { runOnJS(finish)(a, b); });
    }), [from, to, shift, row, finger, pulled, scroll, began, settling, lift, finish, index]);
  // On a computer the arrow keys move a row, as in the browser.
  const keyboard = Platform.OS === "web" ? { tabIndex: 0 as const, onKeyDown: (event: { key: string; preventDefault(): void }) => {
    const by = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
    if (by) { event.preventDefault(); move(index, index + by); }
  } } : {};
  return <GestureDetector gesture={gesture}>
    <View {...keyboard} accessible accessibilityRole="adjustable" accessibilityLabel={label} style={styles.handle}
      accessibilityActions={[{ name: "decrement", label: "Move up" }, { name: "increment", label: "Move down" }]}
      onAccessibilityAction={event => move(index, index + (event.nativeEvent.actionName === "increment" ? 1 : -1))}>
      <GripVertical size={18} color={c.muted} />
    </View>
  </GestureDetector>;
}

/**
 * A list whose rows all have the height `row` and carry a `DragHandle`. A drop shows at once; `onMove` saves it, and
 * the list goes back to `keys` if they haven't followed after a moment.
 */
export function ReorderList<T>({ data, keys, row, render, onMove, header, empty, style, contentContainerStyle }: {
  data: readonly T[]; keys: readonly string[]; row: number; render(item: T, index: number): ReactElement; onMove(from: number, to: number): void;
  header?: ReactElement; empty?: ReactElement | null; style?: StyleProp<ViewStyle>; contentContainerStyle?: StyleProp<ViewStyle>;
}) {
  const list = useAnimatedRef<FlatList>();
  const from = useSharedValue(-1), to = useSharedValue(-1), shift = useSharedValue(0), finger = useSharedValue(0), pulled = useSharedValue(0);
  const scroll = useSharedValue(0), began = useSharedValue(0), content = useSharedValue(0), settling = useSharedValue(false);
  const base = keys.join("\n"), count = keys.length;
  const [held, setHeld] = useState<{ order: readonly string[]; base: string } | null>(null);
  const order = held?.base === base ? heldOrder(keys, held.order) : keys;
  const shown = useMemo(() => {
    if (order === keys) return data;
    const byKey = new Map(keys.map((key, i) => [key, data[i]]));
    return order.map(key => byKey.get(key)!);
  }, [data, keys, order]);
  const live = useRef({ order, base, onMove, count });
  live.current = { order, base, onMove, count };
  useEffect(() => {
    if (!held) return;
    const timer = setTimeout(() => setHeld(null), 4000);
    return () => clearTimeout(timer);
  }, [held]);

  const move = useCallback((a: number, b: number) => {
    const { order, base, onMove, count } = live.current;
    if (a === b || b < 0 || b >= count) return;
    setHeld({ order: moved(order, a, b), base });
    onMove(a, b);
  }, []);
  const [drops, setDrops] = useState(0);
  // Rows can change under a finger, as when the next song starts: what was lifted then stays where it is.
  const lifted = useRef("");
  const finish = useCallback((a: number, b: number) => {
    setDrops(n => n + 1);
    if (lifted.current === live.current.base) move(a, b);
  }, [move]);
  // The rows have their new places in this render, so they stop being moved aside.
  useLayoutEffect(() => { from.value = -1; to.value = -1; settling.value = false; }, [drops, base, from, to, settling]);

  const follow = useFrameCallback(() => {
    if (from.value < 0 || settling.value) return;
    const box = measure(list);
    if (box) {
      const above = finger.value - box.pageY - EDGE, below = finger.value - (box.pageY + box.height - EDGE);
      const pull = above < 0 ? Math.max(-14, above / 5) : below > 0 ? Math.min(14, below / 5) : 0;
      const next = Math.max(0, Math.min(Math.max(0, content.value - box.height), scroll.value + pull));
      if (pull && next !== scroll.value) { scroll.value = next; scrollTo(list, 0, next, false); }
    }
    shift.value = pulled.value + scroll.value - began.value;
    to.value = Math.max(0, Math.min(count - 1, Math.round(from.value + shift.value / row)));
  }, false);
  const lift = useCallback((on: boolean) => {
    follow.setActive(on);
    if (on) lifted.current = live.current.base;
    if (on) void Haptics.selectionAsync();
  }, [follow]);

  const onScroll = useAnimatedScrollHandler({ onScroll: e => { scroll.value = e.contentOffset.y; } });
  const drag = useMemo<Drag>(() => ({ from, to, shift, row, finger, pulled, scroll, began, settling, lift, finish, move }),
    [from, to, shift, row, finger, pulled, scroll, began, settling, lift, finish, move]);
  return <Ctx.Provider value={drag}>
    {/* Clipping goes by where rows were laid out, which would hide one dragged far from there. */}
    <List ref={list} data={shown as T[]} keyExtractor={(_, i) => order[i]} renderItem={({ item, index }) => render(item as T, index)}
      CellRendererComponent={Cell as never} removeClippedSubviews={false} onScroll={onScroll} scrollEventThrottle={16}
      onContentSizeChange={(_, height) => { content.value = height; }} extraData={render} keyboardShouldPersistTaps="handled"
      ListHeaderComponent={header} ListEmptyComponent={empty} style={style} contentContainerStyle={contentContainerStyle} />
  </Ctx.Provider>;
}

const styles = themed(() => ({
  cell: { borderRadius: 12 },
  handle: { width: 44, height: 44, alignItems: "center", justifyContent: "center" },
}));
