// The window around the app on a computer: room for its title bar, a place to drag it by, and the things a browser
// page does that an app shouldn't. On phones this is nothing at all.
import React, { useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { Alert, BackHandler, Platform, Pressable, Share, StyleSheet, View, type AlertButton } from "react-native";
import { SafeAreaInsetsContext } from "react-native-safe-area-context";
import { isLight } from "@mint/client/theme";
import { useWide } from "../hooks/useRoom";
import { colors as c, styles as themed, worn } from "../ui/theme";
import { useThemeVersion } from "../features/settings/theme";
import { Maximize2 } from "../ui/icons";
import { Text } from "../ui/text";
import { desktop } from "./bridge";

/** Windows draws its buttons in the top right corner of this. */
export const TITLE_BAR = 40;

type Question = { title: string; message?: string; buttons: AlertButton[] };
// A property and not a variable of its own: nothing reads it on Android, and the build there then took the variable
// away but left the line that sets it, which crashed the app as it opened.
const dialog: { ask(question: Question): void } = { ask() {} };
if (Platform.OS === "web") {
  // Browsers have no Alert of React Native's own, and calling it does nothing.
  Alert.alert = (title, message, buttons) => dialog.ask({ title, message, buttons: buttons?.length ? buttons : [{ text: "OK" }] });
  if (desktop) Share.share = (async (content: { message?: string; url?: string }) => {
    await navigator.clipboard.writeText((content.message ?? content.url ?? "").split("\n").pop()!);
    dialog.ask({ title: "Link copied", message: "Paste it wherever you want to share it.", buttons: [{ text: "OK" }] });
    return { action: "sharedAction" };
  }) as typeof Share.share;
  // Escape is the computer's back button: it closes whatever opened last. Browsers have no back button otherwise.
  const open: (() => boolean | null | undefined)[] = [];
  BackHandler.addEventListener = (_name, close) => { open.push(close); return { remove: () => { const at = open.lastIndexOf(close); if (at >= 0) open.splice(at, 1); } }; };
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && !event.defaultPrevented && [...open].reverse().some(close => close())) event.preventDefault();
  });
  const style = document.createElement("style");
  // The first name in React Native's own list of fonts, so all usual text gets Mint's (Figtree, SIL Open Font License).
  const type = (file: string, range: string) => `@font-face{font-family:-apple-system;font-weight:300 900;font-display:block;src:url(/fonts/figtree-${file}-wght-normal.woff2) format("woff2");unicode-range:${range}}`;
  style.textContent = `${desktop ? type("latin", "U+0000-00FF,U+0131,U+0152-0153,U+02BB-02BC,U+02C6,U+02DA,U+02DC,U+2000-206F,U+20AC,U+2122,U+2212") + type("latin-ext", "U+0100-02BA,U+1E00-1E9F,U+1EF2-1EFF,U+20A0-20AB") : ""}
    html,body{overscroll-behavior:none;background:#111314}
    ::-webkit-scrollbar{width:10px;height:10px}::-webkit-scrollbar-thumb{background:rgba(128,140,136,.4);border-radius:5px;border:2px solid transparent;background-clip:content-box}::-webkit-scrollbar-thumb:hover{background-color:rgba(128,140,136,.75)}::-webkit-scrollbar-corner{background:transparent}
    ${desktop ? "body{user-select:none;-webkit-user-select:none}input,textarea{user-select:text;-webkit-user-select:text}img{-webkit-user-drag:none}" : ""}
    :focus:not(:focus-visible){outline:none}:focus-visible{outline:2px solid #3fe0a0;outline-offset:2px}input:focus-visible,textarea:focus-visible{outline:none}`;
  document.head.append(style);
}

export function WindowFrame({ children }: { children: ReactNode }) {
  const insets = useContext(SafeAreaInsetsContext), wide = useWide(), version = useThemeVersion();
  const [question, setQuestion] = useState<Question>(), [small, setSmall] = useState(false);
  useEffect(() => desktop?.onSmall(setSmall), []);
  useEffect(() => { if (Platform.OS !== "web") return; dialog.ask = setQuestion; return () => { dialog.ask = () => {}; }; }, []);
  useEffect(() => { desktop?.window({ colors: { bg: c.bg, text: c.text, light: isLight(worn()) } }); }, [version]);
  const room = useMemo(() => insets && (desktop || wide) ? { ...insets, top: TITLE_BAR } : insets, [insets, wide]);
  if (Platform.OS !== "web") return <>{children}</>;
  return <SafeAreaInsetsContext.Provider value={room}>
    {children}
    {desktop && <View style={[st.handle, { WebkitAppRegion: "drag" } as object]} />}
    {desktop && small && <Pressable accessibilityRole="button" accessibilityLabel="Make the window large again" onPress={() => desktop!.window({ small: false })} style={[st.grow, { WebkitAppRegion: "no-drag" } as object]}><Maximize2 key={version} size={15} color={c.text} /></Pressable>}
    {question && <View accessibilityRole="alert" style={st.over}>
      <View style={st.box}>
        <Text accessibilityRole="header" style={st.title}>{question.title}</Text>
        {!!question.message && <Text style={st.message}>{question.message}</Text>}
        <View style={st.buttons}>{question.buttons.map(({ text, style, onPress }) => <Pressable key={text} accessibilityRole="button" onPress={() => { setQuestion(undefined); onPress?.(); }}
          style={[st.button, style !== "cancel" && { backgroundColor: style === "destructive" ? c.danger : c.mint }]}><Text style={[st.label, style !== "cancel" && { color: c.ink }]}>{text}</Text></Pressable>)}</View>
      </View>
    </View>}
  </SafeAreaInsetsContext.Provider>;
}

const st = themed(() => ({
  handle: { position: "absolute", top: 0, left: 0, right: 140, height: TITLE_BAR - 4, zIndex: 1, pointerEvents: "none" },
  grow: { position: "absolute", top: 5, left: 8, zIndex: 2, width: 30, height: 30, borderRadius: 15, alignItems: "center", justifyContent: "center", backgroundColor: "rgba(0,0,0,0.35)" },
  over: { ...StyleSheet.absoluteFillObject, zIndex: 2000, alignItems: "center", justifyContent: "center", padding: 24, backgroundColor: "rgba(0,0,0,0.6)" },
  box: { width: "100%", maxWidth: 420, borderRadius: 20, padding: 24, gap: 10, backgroundColor: c.sheet, borderWidth: StyleSheet.hairlineWidth, borderColor: c.line },
  title: { color: c.text, fontSize: 19, fontWeight: "800" },
  message: { color: c.muted, fontSize: 15, lineHeight: 21 },
  buttons: { flexDirection: "row", flexWrap: "wrap", justifyContent: "flex-end", gap: 8, marginTop: 12 },
  button: { minHeight: 42, paddingHorizontal: 18, borderRadius: 21, alignItems: "center", justifyContent: "center", backgroundColor: c.hover },
  label: { color: c.text, fontSize: 14.5, fontWeight: "700" },
}));
