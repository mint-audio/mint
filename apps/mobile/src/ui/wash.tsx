// The colour behind every page: soft, out of focus and slowly drifting. It stays put while the page
// scrolls, so it never runs out.
import React, { createContext, useContext, useEffect, useId, useState, type ReactNode } from "react";
import { Animated, Easing, Platform, StyleSheet, useWindowDimensions, View } from "react-native";
import { Image } from "expo-image";
import Svg, { Circle, Defs, RadialGradient, Stop } from "react-native-svg";
import type { WashColors } from "@mint/client/home";
import { isLight } from "@mint/client/theme";
import { useLook } from "../hooks/useLook";
import { useReduceMotion } from "../hooks/useReduceMotion";
import { Backdrop } from "./backdrop";
import { Scene } from "./looks";
import { worn } from "./theme";

export type WashLook = { uri?: string; colors?: WashColors };
export const WashContext = createContext<(look: WashLook | undefined) => void>(() => undefined);

/** Colours the current page from what it shows, instead of what is playing. */
export function useWash({ uri, colors }: WashLook) {
  const set = useContext(WashContext);
  const key = colors?.join();
  useEffect(() => { if (uri || key) set({ uri, colors: key?.split(",") as unknown as WashColors }); }, [set, uri, key]);
}

/** A circle that fades to nothing. */
export function Glow({ color, size, x, y }: { color: string; size: number; x: number; y: number }) {
  const id = `glow${useId().replace(/\W/g, "")}`;
  return <Svg width={size} height={size} style={{ position: "absolute", left: x - size / 2, top: y - size / 2 }}>
    <Defs><RadialGradient id={id} cx="50%" cy="50%" r="50%">
      {[[0, 1], [0.35, 0.8], [0.7, 0.25], [1, 0]].map(([at, opacity]) => <Stop key={at} offset={at} stopColor={color} stopOpacity={opacity} />)}
    </RadialGradient></Defs>
    <Circle cx={size / 2} cy={size / 2} r={size / 2} fill={`url(#${id})`} />
  </Svg>;
}

/** How much smaller than the screen the colours are drawn. They are out of focus, so nobody can tell. */
const TINY = 8;
type Move = { x: number; y: number; scale: readonly [number, number]; turn: number };
const ART = { x: 0.3, y: -0.12, scale: [1.75, 1.85], turn: 5 } as const;
const GLOW = { x: -0.4, y: 0.22, scale: [1.65, 1.5], turn: 0 } as const;

/** In a browser Animated runs React on every frame, so there the stylesheet moves the layer, by parts of its own size. */
const sway = ({ x, y, scale, turn }: Move) => {
  const at = (side: number, size: number) => ({ transform: `translate(${side * x * TINY * 50}%,${side * y * TINY * 50}%) rotate(${side * turn}deg) scale(${size * TINY})` });
  return { animationKeyframes: [{ from: at(-1, scale[0]), to: at(1, scale[1]) }], animationDuration: "28s", animationTimingFunction: "cubic-bezier(0.37,0,0.63,1)", animationIterationCount: "infinite", animationDirection: "alternate" } as object;
};
const onWeb = Platform.OS === "web", SWAY = onWeb ? StyleSheet.create({ art: sway(ART), glow: sway(GLOW) }) : undefined;

/**
 * Drawn once, tiny, into a picture the GPU keeps; after that only the picture moves and is stretched over the
 * screen. Full-size blurred layers redrawn on every frame are what makes a phone stutter.
 */
function Layer({ drift, move, runs, children }: { drift: Animated.Value; move: Move; runs: boolean; children: ReactNode }) {
  const { width, height } = useWindowDimensions();
  const between = (from: number, to: number) => drift.interpolate({ inputRange: [0, 1], outputRange: [from, to] });
  const w = Math.ceil(width / TINY), h = Math.ceil(height / TINY);
  const place = { position: "absolute", width: w, height: h, left: (width - w) / 2, top: (height - h) / 2, overflow: "hidden" } as const;
  if (SWAY) return <View style={[place, move === ART ? SWAY.art : SWAY.glow, { animationPlayState: runs ? "running" : "paused" } as object]}>{children}</View>;
  return <Animated.View renderToHardwareTextureAndroid shouldRasterizeIOS style={{ ...place,
    transform: [{ translateX: between(-move.x * width / 2, move.x * width / 2) }, { translateY: between(-move.y * height / 2, move.y * height / 2) },
      { rotate: drift.interpolate({ inputRange: [0, 1], outputRange: [`${-move.turn}deg`, `${move.turn}deg`] }) },
      { scale: between(move.scale[0] * TINY, move.scale[1] * TINY) }] }}>{children}</Animated.View>;
}

/** Text stays readable on any colour. Mixed into the colours themselves: one full-screen layer less. */
const SHADE = 0.57;
const parts = (color: string) => [1, 3, 5].map(at => parseInt(color.slice(at, at + 2), 16));
/** What the colours fade into: near black, or the page itself when the theme is light. */
const shade = () => { const theme = worn(); return isLight(theme) ? parts(theme.colors.surface) : [12, 14, 16]; };
const dim = (color: string) => { const into = shade(); return `rgb(${parts(color).map((value, i) => Math.round(value * (1 - SHADE) + into[i]! * SHADE)).join(",")})`; };

export function Wash({ uri, under, colors, moving = true }: WashLook & { /** A second cover, so plain artwork still has colour. */ under?: string; /** Only the page on screen moves. */ moving?: boolean }) {
  const { width, height } = useWindowDimensions();
  const [drift] = useState(() => new Animated.Value(0));
  const { look } = useLook(), still = useReduceMotion() || !look.movingBackground;
  useEffect(() => {
    if (onWeb || !moving || still) return;
    const to = (toValue: number) => Animated.timing(drift, { toValue, duration: 28_000, easing: Easing.inOut(Easing.sin), useNativeDriver: true, isInteraction: false });
    // The system's own animation driver moves views directly, without touching the rest of the page.
    const loop = Animated.loop(Animated.sequence([to(1), to(0)]));
    loop.start();
    return () => loop.stop();
  }, [moving, still, drift]);
  if (worn().look !== "plain") return <Scene />;
  if (worn().backdrop === "theme") return <Backdrop theme={worn()} />;
  if (!look.colorfulBackground || (!uri && !colors)) return null;
  const w = width / TINY, h = height / TINY, size = Math.max(w * 1.5, h * 0.8);
  return <View pointerEvents="none" style={[StyleSheet.absoluteFill, { overflow: "hidden" }]}>
    {uri ? <Layer drift={drift} move={ART} runs={moving && !still}>
      <Picture uri={uri} />
      {!!under && under !== uri && <View style={[StyleSheet.absoluteFill, { opacity: 0.4 }]}><Picture uri={under} /></View>}
      <View style={[StyleSheet.absoluteFill, { backgroundColor: `rgba(${shade().join(",")},${SHADE})` }]} />
    </Layer> : <View style={[StyleSheet.absoluteFill, { backgroundColor: colors && dim(colors[1]), opacity: 0.55 }]} />}
    {/* Over artwork the glows are faint: just enough that a gray cover still has colour. */}
    {!!colors && <Layer drift={drift} move={GLOW} runs={moving && !still}>
      <View style={[StyleSheet.absoluteFill, { opacity: uri ? 0.55 : 1 }]}>
        <Glow color={dim(colors[0])} size={size} x={w * 0.2} y={h * 0.2} />
        <Glow color={dim(colors[2])} size={size} x={w * 0.8} y={h * 0.82} />
        <Glow color={dim(colors[1])} size={size * 0.75} x={w * 0.75} y={h * 0.45} />
      </View>
    </Layer>}
  </View>;
}

function Picture({ uri }: { uri: string }) {
  return <Image source={uri} blurRadius={Platform.OS === "web" ? 12 : 24} transition={600} style={vivid} contentFit="cover" />;
}
const vivid = { ...StyleSheet.absoluteFillObject, filter: "saturate(2.4)" } as object;
