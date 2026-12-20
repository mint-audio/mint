// What a theme's `look` and `layout` mean on a phone: the scenery behind the pages, the frame around them, and how
// its buttons, places and player are drawn. The web's version is apps/web/src/browser/looks.css.
import React, { useContext, useEffect, useState, type ReactNode } from "react";
import { Animated, Easing, StyleSheet, useWindowDimensions, View, type ImageSourcePropType, type TextStyle, type ViewStyle } from "react-native";
import { SafeAreaInsetsContext } from "react-native-safe-area-context";
import { SvgXml } from "react-native-svg";
import { Image } from "expo-image";
import { coverInks, type Theme, type WordKey } from "@mint/client/theme";
import { useReduceMotion } from "../hooks/useReduceMotion";
import { Text } from "./text";
import { colors as c, worn } from "./theme";

type Skin = {
  /** Large buttons and cards. */
  face: ViewStyle; faceText: TextStyle;
  greeting: TextStyle; section?: TextStyle;
  dock: ViewStyle; tab: ViewStyle; tabOn: ViewStyle; label: TextStyle; labelOn: TextStyle; /** The places are words alone. */ plainTabs?: true;
  mini: ViewStyle; play: ViewStyle; playInk: string;
  /** Text and lines in the mini player and around the places, when they differ from the page's. */
  ink?: string; quiet?: string;
};
const bevel = "inset 2px 2px 0 rgba(255,255,255,0.65), inset -2px -2px 0 rgba(0,0,0,0.35)";
const shadowed = (color: string): TextStyle => ({ textShadowColor: color, textShadowOffset: { width: 2, height: 2 }, textShadowRadius: 0 });

const SKINS: Record<Exclude<Theme["look"], "plain">, Skin> = {
  blocks: {
    face: { backgroundColor: "#6f6f6f", borderWidth: 2, borderColor: "#000000", borderRadius: 0, boxShadow: "inset 2px 2px 0 #a8a8a8, inset -2px -3px 0 #4c4c4c" }, faceText: { color: "#ffffff", ...shadowed("#333333") },
    greeting: { color: "#ffffff", fontSize: 40, textAlign: "center", ...shadowed("#2b2b2b"), textShadowOffset: { width: 4, height: 4 } },
    dock: { backgroundColor: "transparent", paddingHorizontal: 10, borderTopWidth: 0, gap: 0 },
    tab: { backgroundColor: "rgba(0,0,0,0.55)", borderWidth: 3, borderColor: "#8b8b8b", borderRadius: 0 }, tabOn: { borderColor: "#ffffff", backgroundColor: "rgba(60,60,60,0.75)", transform: [{ scale: 1.05 }] },
    label: { color: "#ffffff", ...shadowed("#2b2b2b"), textShadowOffset: { width: 1, height: 1 } }, labelOn: { color: "#ffff55" },
    mini: { backgroundColor: "#c6c6c6", borderWidth: 2, borderColor: "#000000", borderRadius: 0, boxShadow: bevel }, play: { backgroundColor: "#6f6f6f", borderWidth: 2, borderColor: "#000000", borderRadius: 0, boxShadow: "inset 2px 2px 0 #a8a8a8, inset -2px -3px 0 #4c4c4c" }, playInk: "#ffffff",
  },
  desktop95: {
    face: { backgroundColor: "#c0c0c0", borderRadius: 0, boxShadow: bevel }, faceText: { color: "#000000" },
    greeting: { color: "#000080", fontSize: 28 },
    dock: { backgroundColor: "#c0c0c0", boxShadow: "inset 0 2px 0 #ffffff", gap: 4, paddingHorizontal: 6, paddingTop: 6, borderTopWidth: 0 },
    tab: { flexDirection: "row", minHeight: 42, backgroundColor: "#c0c0c0", borderRadius: 0, boxShadow: bevel }, tabOn: { backgroundColor: "#dedede", boxShadow: "inset 2px 2px 0 rgba(0,0,0,0.45), inset -2px -2px 0 #ffffff" },
    label: { color: "#000000", fontSize: 11 }, labelOn: { fontWeight: "800" },
    mini: { backgroundColor: "#c0c0c0", borderRadius: 0, borderWidth: 0, boxShadow: bevel }, play: { backgroundColor: "#c0c0c0", borderRadius: 0, boxShadow: bevel }, playInk: "#000000",
  },
  terminal: {
    face: { backgroundColor: "transparent", borderWidth: 1, borderColor: "#2f5a22", borderRadius: 0 }, faceText: { color: "#7dff57" },
    greeting: { color: "#7dff57", fontSize: 30, textShadowColor: "#7dff57", textShadowRadius: 8 },
    dock: { backgroundColor: "#050803", borderTopWidth: 1, borderTopColor: "#2f5a22" }, plainTabs: true, tab: { minHeight: 48, borderRadius: 0 }, tabOn: { backgroundColor: "#7dff57" },
    label: { color: "#73b95d", fontSize: 15 }, labelOn: { color: "#04140a" },
    mini: { backgroundColor: "#050803", borderWidth: 1, borderColor: "#7dff57", borderRadius: 0 }, play: { backgroundColor: "#7dff57", borderRadius: 0 }, playInk: "#04140a",
  },
  pocket: {
    face: { backgroundColor: "#c4d478", borderWidth: 2, borderColor: "#16300f", borderRadius: 0, boxShadow: "3px 3px 0 #50702f" }, faceText: { color: "#16300f" },
    greeting: { color: "#16300f", fontSize: 38, textAlign: "center" },
    dock: { backgroundColor: "#c9c5ba", borderTopWidth: 0, gap: 6, paddingHorizontal: 12, paddingTop: 8 }, tab: { backgroundColor: "#2b2b31", borderRadius: 10, minHeight: 56, boxShadow: "0 3px 0 #111114" }, tabOn: { backgroundColor: "#8c1d4f", boxShadow: "0 1px 0 #4e0c29" },
    label: { color: "#d6d6de" }, labelOn: { color: "#ffffff" },
    mini: { backgroundColor: "#a9bd5c", borderWidth: 5, borderColor: "#55566a", borderRadius: 8 }, play: { backgroundColor: "#8c1d4f", boxShadow: "0 4px 0 #4e0c29" }, playInk: "#ffffff",
  },
  hifi: {
    face: { backgroundColor: "#fffaf0", borderWidth: 1, borderColor: "#d8c6a3", boxShadow: "0 6px 14px rgba(60,30,5,0.14)" }, faceText: { color: "#2a1a0e" },
    greeting: { color: "#2a1a0e", fontSize: 42, fontStyle: "italic", fontWeight: "400" }, section: { fontStyle: "italic", fontWeight: "400", fontSize: 25 },
    dock: { backgroundColor: "#4f2a14", borderTopWidth: 0, gap: 6, paddingHorizontal: 10, paddingTop: 8 }, tab: { backgroundColor: "#e6dfd0", borderRadius: 4, minHeight: 52, boxShadow: "inset 0 1px 0 #ffffff, 0 2px 3px rgba(0,0,0,0.4)" }, tabOn: { backgroundColor: "#2a1a0e", boxShadow: "inset 0 2px 5px #000000" },
    label: { color: "#3a3228" }, labelOn: { color: "#ffb545", textShadowColor: "#ff9a1f", textShadowRadius: 8 },
    mini: { backgroundColor: "#5a3219", borderWidth: 1, borderColor: "#2d1608", borderRadius: 6 }, play: { backgroundColor: "#e9e2d2", boxShadow: "0 3px 8px rgba(0,0,0,0.4), inset 0 0 0 2px #ffffff" }, playInk: "#3a2410", ink: "#fbe9cf", quiet: "#d9bd98",
  },
  arcade: {
    face: { backgroundColor: "rgba(40,14,90,0.88)", borderWidth: 1, borderColor: "#8a3be0", borderRadius: 3, boxShadow: "inset 0 0 22px rgba(138,59,224,0.5)" }, faceText: { color: "#ffffff" },
    greeting: { color: "#ffffff", fontSize: 34, fontStyle: "italic", textShadowColor: "#ff3fa4", textShadowRadius: 18 }, section: { textTransform: "uppercase", fontSize: 17, textShadowColor: "#ff3fa4", textShadowRadius: 12 },
    dock: { backgroundColor: "rgba(10,3,24,0.92)", borderTopWidth: 0, gap: 4, paddingHorizontal: 14, paddingTop: 8 }, tab: { backgroundColor: "rgba(60,20,120,0.7)", borderWidth: 1, borderColor: "#8a3be0", borderRadius: 0, minHeight: 50, transform: [{ skewX: "-12deg" }] }, tabOn: { backgroundColor: "#ff3fa4", borderColor: "#ffb36b", boxShadow: "0 0 18px rgba(255,63,164,0.8)" },
    label: { color: "#d3b5f5", textTransform: "uppercase" }, labelOn: { color: "#22000f" },
    mini: { backgroundColor: "rgba(12,3,30,0.94)", borderWidth: 1, borderColor: "#6ff3ff", borderRadius: 0, boxShadow: "0 0 20px rgba(0,200,255,0.5)" }, play: { backgroundColor: "#ff3fa4", boxShadow: "0 0 22px rgba(255,63,164,0.8)" }, playInk: "#22000f",
  },
  press: {
    face: { backgroundColor: "transparent", borderTopWidth: 2, borderTopColor: "#151310", borderRadius: 0 }, faceText: { color: "#151310" },
    greeting: { color: "#151310", fontSize: 44, textAlign: "center", borderBottomWidth: 3, borderBottomColor: "#151310" }, section: { fontSize: 27 },
    dock: { backgroundColor: "#f6f2e9", borderTopWidth: 3, borderTopColor: "#151310" }, plainTabs: true, tab: { minHeight: 50, borderRadius: 0 }, tabOn: { boxShadow: "inset 0 3px 0 #9c1c1c" },
    label: { color: "#151310", fontSize: 12, textTransform: "uppercase" }, labelOn: { color: "#9c1c1c" },
    mini: { backgroundColor: "#f6f2e9", borderRadius: 0, borderWidth: 0, borderTopWidth: 1, borderColor: "#151310" }, play: { backgroundColor: "#151310", borderRadius: 0 }, playInk: "#f6f2e9",
  },
};
/** Undefined with Mint's own look, and for themes that only change colours. */
export const skin = (): Skin | undefined => { const { look } = worn(); return look === "plain" ? undefined : SKINS[look]; };

/** What the theme calls a place, or its usual name. */
export const word = (key: WordKey, usual: string) => worn().words[key] || usual;

/** A cover as the theme shows it. The server redraws it; a picture from elsewhere or saved on this phone stays as it is. */
export function coverUrl(uri: string): string {
  const theme = worn(), mode = theme.layout.covers;
  if (mode === "usual" || !/\/api\/(image\?|artwork\/|plugins\/[\da-f-]{36}\/picture\?)/.test(uri)) return uri;
  const inks = mode === "pixel" ? "" : `&inks=${coverInks(theme).map(ink => ink.slice(1)).join("-")}`;
  return `${uri}${uri.includes("?") ? "&" : "?"}look=${mode}${inks}`;
}

/** The game's own pictures, when this Mint has them (`game_textures` in the launcher). */
export type GamePictures = Partial<Record<"home" | "search" | "mix" | "library" | "view" | "heart", string>>;
let game: GamePictures = {};
const watching = new Set<() => void>();
export function wearGame(pictures: GamePictures | null | undefined) {
  game = pictures ?? {};
  watching.forEach(tell => tell());
}
export function useGame(): GamePictures {
  const [, tell] = useState(0);
  useEffect(() => { const listener = () => tell(n => n + 1); watching.add(listener); return () => { watching.delete(listener); }; }, []);
  return game;
}
const ITEMS = {
  home: require("../../../web/public/looks/item-home.png"), search: require("../../../web/public/looks/item-search.png"),
  mix: require("../../../web/public/looks/item-mix.png"), library: require("../../../web/public/looks/item-library.png"),
} as Record<"home" | "search" | "mix" | "library", ImageSourcePropType>;
const VIEW = require("../../../web/public/looks/blocks.png");

/** The thing that stands for a place in the Blocks theme, or null where an icon does. */
export function PlaceItem({ place, size }: { place: string; size: number }) {
  const pictures = useGame(), source = (pictures as Record<string, typeof ITEMS.home | undefined>)[place] ?? (ITEMS as Record<string, typeof ITEMS.home | undefined>)[place];
  return <Image source={source} contentFit="contain" style={{ width: size, height: size }} />;
}
/** Whether the theme has things of its own for places. A plugin's page may have none. */
export const hasItems = (place = "home") => worn().look === "blocks" && place in ITEMS;

const ROAD = `<svg viewBox="0 0 400 800" preserveAspectRatio="xMidYMid slice" xmlns="http://www.w3.org/2000/svg"><defs>
  <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0a0318"/><stop offset="0.7" stop-color="#2a0a57"/><stop offset="1" stop-color="#7a1f86"/></linearGradient>
  <linearGradient id="sun" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffe45c"/><stop offset="0.5" stop-color="#ff8a3c"/><stop offset="1" stop-color="#ff2f92"/></linearGradient>
  <linearGradient id="fade" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0d0320" stop-opacity="0"/><stop offset="1" stop-color="#0d0320" stop-opacity="0.8"/></linearGradient></defs>
  <rect width="400" height="520" fill="url(#sky)"/><path d="M70 520a190 190 0 0 1 380 0z" fill="url(#sun)"/>
  ${[[418, 5], [442, 8], [467, 11], [494, 14]].map(([y, h]) => `<rect y="${y}" width="400" height="${h}" fill="#5a1775"/>`).join("")}
  <rect y="520" width="400" height="280" fill="#0d0320"/><rect y="518" width="400" height="3" fill="#ff4fd0"/>
  ${Array.from({ length: 25 }, (_, at) => `<path d="M${200 + (at - 12) * 16} 520L${200 + (at - 12) * 110} 800" stroke="#c43cff" stroke-width="1.4"/>`).join("")}
  ${[530, 543, 560, 583, 614, 655, 710, 780].map(y => `<path d="M0 ${y}H400" stroke="#c43cff" stroke-width="1.4"/>`).join("")}
  <rect y="520" width="400" height="280" fill="url(#fade)"/></svg>`;
const LINES = (color: string, gap: number, across = false) => `<svg xmlns="http://www.w3.org/2000/svg" width="100%" height="100%"><defs><pattern id="l${gap}" width="${gap}" height="${gap}" patternUnits="userSpaceOnUse"><rect width="${gap}" height="1" fill="${color}"/>${
  across ? `<rect width="1" height="${gap}" fill="${color}"/>` : ""}</pattern></defs><rect width="100%" height="100%" fill="url(#l${gap})"/></svg>`;

/** Behind everything on a page. Null when the theme has none of its own. */
export function Scene() {
  const { width, height } = useWindowDimensions(), pictures = useGame();
  const { look, colors } = worn(), fill = { width, height };
  const around = { ...StyleSheet.absoluteFillObject, overflow: "hidden" as const };
  if (look === "blocks") return <View pointerEvents="none" style={around}>
    <Image source={pictures.view ?? VIEW} contentFit="cover" style={StyleSheet.absoluteFill} />
    {/* The panel that pages sit on; the view shows around it and behind the places. */}
    <SafeAreaInsetsContext.Consumer>{insets => <View style={{ position: "absolute", top: (insets?.top ?? 0) + 2, bottom: 0, left: 5, right: 5, backgroundColor: "#c6c6c6", opacity: 0.93, borderWidth: 2, borderColor: "#000000", boxShadow: bevel }} />}</SafeAreaInsetsContext.Consumer>
  </View>;
  if (look === "arcade") return <View pointerEvents="none" renderToHardwareTextureAndroid style={[around, { backgroundColor: colors.bg }]}>
    <SvgXml xml={ROAD} {...fill} preserveAspectRatio="xMidYMid slice" /><View style={[StyleSheet.absoluteFill, { backgroundColor: "rgba(10,3,24,0.42)" }]} /></View>;
  if (look === "terminal") return <View pointerEvents="none" renderToHardwareTextureAndroid style={[around, { backgroundColor: colors.bg }]}><SvgXml xml={LINES("rgba(125,255,87,0.07)", 3)} {...fill} /></View>;
  if (look === "pocket") return <View pointerEvents="none" renderToHardwareTextureAndroid style={[around, { backgroundColor: colors.surface }]}><SvgXml xml={LINES("rgba(22,48,15,0.07)", 3, true)} {...fill} /></View>;
  if (look === "plain") return null;
  return <View pointerEvents="none" style={[around, { backgroundColor: colors.surface }]} />;
}

const BARS: Partial<Record<Theme["look"], number>> = { desktop95: 30, pocket: 26, hifi: 10 };
/** The edges of a page: a window's title bar, a handheld's screen. Pages start below it on their own, as they do below the status bar. */
export function Frame({ title, children }: { title: string; children: ReactNode }) {
  const insets = useContext(SafeAreaInsetsContext), { look, app } = worn(), bar = BARS[look];
  if (!bar || !insets) return <>{children}</>;
  const top = insets.top + bar;
  return <SafeAreaInsetsContext.Provider value={{ ...insets, top }}>
    {children}
    {look === "pocket" && <View pointerEvents="none" style={[StyleSheet.absoluteFill, { borderColor: "#55566a", borderWidth: 7, borderTopWidth: 0, zIndex: 19 }]} />}
    <View pointerEvents="none" style={{ position: "absolute", top: 0, left: 0, right: 0, height: top, zIndex: 20, justifyContent: "flex-end", backgroundColor: look === "desktop95" ? "#008080" : look === "pocket" ? "#55566a" : "#4f2a14" }}>
      {look === "desktop95" && <View style={{ height: bar, flexDirection: "row", alignItems: "center", gap: 3, paddingHorizontal: 5, backgroundColor: "#000080", borderTopWidth: 2, borderColor: "#dfdfdf" }}>
        <Text style={{ fontSize: 14 }}>{app.mark}</Text>
        <Text numberOfLines={1} style={{ flex: 1, marginLeft: 4, color: "#ffffff", fontSize: 14, fontWeight: "700" }}>{title ? `${title} - ${app.name}` : app.name}</Text>
        {["_", "□", "×"].map(key => <View key={key} style={{ width: 21, height: 19, alignItems: "center", justifyContent: "center", backgroundColor: "#c0c0c0", boxShadow: bevel }}><Text style={{ color: "#000000", fontSize: 12, lineHeight: 15, fontWeight: "800" }}>{key}</Text></View>)}
      </View>}
      {look === "pocket" && <View style={{ height: bar, flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 10 }}>
        <View style={{ width: 8, height: 8, borderRadius: 4, backgroundColor: "#ff3b30", boxShadow: "0 0 8px #ff3b30" }} /><Text style={{ color: "#c9cad8", fontSize: 11 }}>DOT MATRIX WITH STEREO SOUND</Text></View>}
    </View>
  </SafeAreaInsetsContext.Provider>;
}

/** The large cover of the song that plays: a turning record in Hi-Fi, a small screen in Pocket, the cover itself elsewhere. */
export function Stage({ size, playing, children }: { size: number; playing: boolean; children(size: number): ReactNode }) {
  const { look, layout } = worn(), still = useReduceMotion(), turns = layout.cards === "record" && playing && !still;
  const [turn] = useState(() => new Animated.Value(0));
  useEffect(() => {
    if (!turns) return;
    const loop = Animated.loop(Animated.timing(turn, { toValue: 1, duration: 1800, easing: Easing.linear, useNativeDriver: true, isInteraction: false }));
    loop.start();
    return () => loop.stop();
  }, [turns, turn]);
  if (layout.cards === "record") {
    const disc = size * 0.86, label = disc * 0.42;
    return <View style={{ width: size, height: size, borderRadius: 10, backgroundColor: "#d8d2c4", boxShadow: "0 12px 26px rgba(40,20,5,0.4), inset 0 1px 0 #ffffff", alignItems: "center", justifyContent: "center" }}>
      <Animated.View renderToHardwareTextureAndroid style={{ width: disc, height: disc, borderRadius: disc / 2, backgroundColor: "#191715", alignItems: "center", justifyContent: "center",
        transform: [{ rotate: turn.interpolate({ inputRange: [0, 1], outputRange: ["0deg", "360deg"] }) }] }}>
        {[0.95, 0.86, 0.77, 0.68, 0.59, 0.5].map(share => <View key={share} style={{ position: "absolute", width: disc * share, height: disc * share, borderRadius: disc, borderWidth: 1, borderColor: "#37322d" }} />)}
        <View style={{ width: label, height: label, borderRadius: label / 2, overflow: "hidden" }}>{children(label)}</View>
        <View style={{ position: "absolute", width: 9, height: 9, borderRadius: 5, backgroundColor: "#e9e4d8" }} />
      </Animated.View>
      <View style={{ position: "absolute", right: size * 0.07, top: size * 0.05, height: size * 0.62, width: size * 0.06, alignItems: "center", transform: [{ rotate: playing ? "20deg" : "2deg" }], transformOrigin: "50% 6%" }}>
        <View style={{ width: size * 0.06, height: size * 0.06, borderRadius: size * 0.03, backgroundColor: "#8d887c" }} />
        <View style={{ width: 5, flex: 1, backgroundColor: "#f2eee4", boxShadow: "2px 3px 4px rgba(0,0,0,0.4)" }} />
        <View style={{ width: 14, height: 24, borderRadius: 3, backgroundColor: "#2a2622" }} />
      </View>
    </View>;
  }
  const edge = look === "pocket" ? { borderWidth: 14, borderColor: "#55566a", borderRadius: 14 } : look === "blocks" ? { borderWidth: 10, borderColor: "#8b5a2b", boxShadow: "0 0 0 3px #4a2f16" } : look === "desktop95" ? { borderWidth: 5, borderColor: "#c0c0c0", boxShadow: bevel }
    : look === "arcade" ? { borderWidth: 2, borderColor: "#6ff3ff", boxShadow: "0 0 30px rgba(255,63,164,0.8)" } : look === "terminal" ? { borderWidth: 1, borderColor: "#7dff57" } : look === "press" ? { borderWidth: 1, borderColor: "#151310" } : null;
  return edge ? <View style={[{ width: size, height: size, overflow: "visible" }, edge]}>{children(size - edge.borderWidth * 2)}</View> : <>{children(size)}</>;
}

/** Around a cover in lists of albums and playlists. */
export function Sleeve({ size, round, children }: { size: number; round?: boolean; children(size: number): ReactNode }) {
  const { cards } = worn().layout;
  if (cards === "slot") return <View style={{ width: size, height: size, padding: 5, backgroundColor: c.elevated, boxShadow: "inset 2px 2px 0 rgba(0,0,0,0.5), inset -2px -2px 0 rgba(255,255,255,0.7)" }}>{children(size - 10)}</View>;
  if (cards === "record" && !round) return <View style={{ width: size, height: size }}>
    <View style={{ position: "absolute", right: 0, top: size * 0.06, width: size * 0.88, height: size * 0.88, borderRadius: size, backgroundColor: "#191715", alignItems: "center", justifyContent: "center" }}><View style={{ width: size * 0.5, height: size * 0.5, borderRadius: size, borderWidth: 1, borderColor: "#3d3832" }} /></View>
    <View style={{ width: size * 0.88, height: size * 0.88, marginTop: size * 0.06, boxShadow: "2px 4px 8px rgba(40,20,5,0.35)" }}>{children(size * 0.88)}</View></View>;
  if (cards === "photo") return <View style={{ width: size, height: size, alignItems: "center", paddingTop: 8, backgroundColor: "#ffffff", transform: [{ rotate: "-1.5deg" }], boxShadow: "0 4px 10px rgba(0,0,0,0.3)" }}>{children(size - 26)}</View>;
  if (cards === "icon") return <View style={{ width: size, height: size, alignItems: "center", justifyContent: "center" }}>{children(size * 0.72)}</View>;
  return <>{children(size)}</>;
}
