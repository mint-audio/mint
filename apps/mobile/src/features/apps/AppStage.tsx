// Pages that plugins draw themselves, in the app: Mint's web page with their sealed frame, so that there is one to make
// better. It stays where it is while other pages show, because it may make sound.
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, BackHandler, Platform, Pressable, StyleSheet, View, useWindowDimensions } from "react-native";
import { Text } from "../../ui/text";
import { createAudioPlayer } from "expo-audio";
import * as FS from "expo-file-system/legacy";
import * as Sharing from "expo-sharing";
import { ChevronDown, Pause, Play, X } from "../../ui/icons";
import Animated, { useAnimatedStyle, useSharedValue, withTiming } from "react-native-reanimated";
import { SafeAreaView } from "react-native-safe-area-context";
import { WebView } from "react-native-webview";
import { desktop } from "../../desktop/bridge";
import { artworkUrl } from "@mint/client/wrapped";
import { appPath, type AppOpen, type AppPlay } from "@mint/client/app-page";
import type { Shared } from "../../navigation/RootNavigator";
import { useSheet } from "../../ui/sheets";
import { Actions } from "../../ui/trackActions";
import type { Route, ScreenProps, Track } from "../../types";
import type { NativePlayer } from "../player/engine";
import { remote } from "../player/remote";
import { Art } from "../../ui/primitives";
import { colors as c, styles as themed } from "../../ui/theme";
import { djFeature } from "@mint/client/features";
import { tileTracks } from "../discover/tiles";
import { useFeature, useFeatures } from "../plugins/load";
import { askScript, createShadow, readMessage, staysInside, type Ask, type Sound } from "./bridge";
import { StageContext, useStage, useStageForSheets, type Stage } from "./stage";

/** How long the DJ waits for a page to say that it has a set. */
const SET_MS = 9000;

export function StageProvider({ screen, go, children }: { screen: Shared; go(route: Route): void; children: React.ReactNode }) {
  const { client, offline, notify } = screen, sheet = useSheet(), player = screen.player as NativePlayer;
  const [sound, setSound] = useState<Sound | null>(null), features = useFeatures(), [place, setPlace] = useState<{ feature: string; path: string }>();
  // The page needs a browser engine of its own, which the preview hasn't.
  const able = !offline && (Platform.OS !== "web" || !!desktop);
  const [visible, setVisible] = useState(false), [round, setRound] = useState(0), [state, setState] = useState<"off" | "loading" | "ready" | "failed">("off");
  const view = useRef<WebView>(null), waiting = useRef<Ask[]>([]), ready = useRef(false), reloaded = useRef(0);
  const latest = useRef({ player, notify });
  latest.current = { player, notify };

  const ask = useCallback((next: Ask) => {
    if (ready.current) view.current?.injectJavaScript(askScript(next)); else waiting.current.push(next);
  }, []);
  const shadow = useMemo(() => createShadow(client, source => createAudioPlayer(source, { updateInterval: 500, keepAudioSessionActive: true }), ask), [client, ask]);
  useEffect(() => () => shadow.release(), [shadow]);

  const load = useCallback(() => { ready.current = false; shadow.release(); setSound(null); setState("loading"); setRound(n => n + 1); }, [shadow]);
  /** A page that isn't there yet comes with its sign-in, and starts there. */
  const prepare = useCallback((feature: string, page: string) => { if (ready.current || state === "loading") return; setPlace({ feature, path: appPath(feature, { page }) }); load(); }, [load, state]);
  const seen = useCallback(() => { ask({ shown: true }); setVisible(true); }, [ask]);
  const show = useCallback((feature: string, page: string, next: Ask) => { prepare(feature, page); ask(next); seen(); }, [prepare, ask, seen]);
  const sets = useRef(new Map<number, (has: boolean) => void>());
  const dj = useCallback(async () => {
    const feature = djFeature(features), page = feature?.pages.find(page => page.app && !page.admin)?.id;
    if (!able || !feature || !page || remote.inJam) return false;
    if (feature.id !== "mix") {
      const n = Date.now();
      const has = await new Promise<boolean>(resolve => { sets.current.set(n, resolve); setTimeout(() => resolve(false), SET_MS); prepare(feature.id, page); ask({ dj: n }); });
      sets.current.delete(n);
      if (has) seen();
      return has;
    }
    // Mix says at once whether a set is ready, without its page.
    try {
      const { mix } = await client.request<{ mix: { id: string } | null }>("/api/player/mixes", "POST", { title: "Mint DJ", from: { auto: true, ready: true }, vibe: "party", bold: "club", stay: "medium", size: 6 });
      if (mix) show(feature.id, page, { hear: mix.id });
      return !!mix;
    } catch { return false; }
  }, [able, features, client, show, prepare, ask, seen]);
  const hide = useCallback(() => { ask({ shown: false }); setVisible(false); }, [ask]);

  useEffect(() => {
    if (!visible) return;
    const back = BackHandler.addEventListener("hardwareBackPress", () => { if (ready.current) ask({ do: "back" }); else hide(); return true; });
    return () => back.remove();
  }, [visible, ask, hide]);

  // Whichever started last is heard. Another device's music is its own.
  const others = player.playing && !player.device, sounding = !!sound?.playing, before = useRef({ others, sounding });
  useEffect(() => {
    const was = before.current;
    before.current = { others, sounding };
    if (sounding && !was.sounding && others) latest.current.player.toggle();
    else if (others && !was.others && sound) ask({ do: "close" });
  }, [others, sounding, sound, ask]);

  const save = async ({ address, name }: { address: string; name: string }) => {
    if (!address.startsWith("/api/features/")) return;
    const [, start = name, end = ""] = /^(.*)\.([a-z0-9]{1,5})$/i.exec(name) ?? [], folder = `${FS.cacheDirectory}plugins/`, to = `${folder}${start.replace(/[^\p{L}\p{N} _-]/gu, "").trim().slice(0, 80) || "File"}${end && `.${end}`}`;
    try {
      notify("Getting your file…");
      await FS.deleteAsync(folder, { idempotent: true });
      await FS.makeDirectoryAsync(folder, { intermediates: true });
      const { status } = await FS.downloadAsync(client.url(address)!, to, { headers: client.studio().headers });
      if (status !== 200) throw new Error();
      await Sharing.shareAsync(to, { mimeType: end === "m4a" ? "audio/mp4" : undefined, dialogTitle: start });
    } catch { notify("The file couldn’t be saved. Try again."); }
  };
  /** Songs a page wants to hear from Mint's own player. */
  const play = async (what: AppPlay) => {
    if ("song" in what) return;
    const { list, flow } = what, { player } = latest.current;
    if (list.kind === "queue") return void (flow ? player.mix?.() : !player.playing && player.toggle());
    try {
      const tracks = await tileTracks(client, { kind: list.kind, id: list.kind === "playlist" ? list.id : "" });
      if (!tracks?.length) return notify("No playable songs yet.");
      if (flow && player.mix) void player.mix(tracks); else player.play(tracks);
    } catch { notify("The songs couldn’t load. Try again."); }
  };
  const leaveTo = (open: AppOpen) => {
    hide();
    if (open.to === "liked") return go({ kind: "likes", title: "Liked Songs" });
    go("id" in open ? { kind: open.to, id: open.id, title: open.title } : { kind: open.to } as Route);
  };
  const hear = (text: string) => {
    const told = readMessage(text);
    if (told.ready) { ready.current = true; setState("ready"); for (const next of waiting.current.splice(0)) ask(next); }
    if (told.leave) hide();
    if (told.signedOut) {
      // Its sign-in ends with the app's, so a new one is there for the asking; once, or it would go on forever.
      if (Date.now() - reloaded.current > 60_000) { reloaded.current = Date.now(); load(); } else { ready.current = false; setState("failed"); }
    }
    if (told.song) { hide(); player.play([told.song], 0); }
    if (told.play) { hide(); void play(told.play); }
    if (told.file) void save(told.file);
    if (told.menu) {
      const { id, title, artist, album, art } = told.menu, track: Track = { id, title, artist, album: album ?? undefined, thumb: art ? artworkUrl(id) : undefined };
      const there: ScreenProps = { ...screen, route: { kind: "library" }, go: route => { hide(); go(route); }, back() {}, actions() {} };
      sheet(close => <Actions screen={there} track={track} remove={screen.remove} close={close} />);
    }
    if (told.open) leaveTo(told.open);
    if (told.playlist) leaveTo({ to: "playlist", ...told.playlist });
    if (told.dj !== undefined) sets.current.get(told.dj)?.(!!told.set);
    if (told.sound !== undefined) {
      // On a computer the page itself has the media buttons.
      if (!desktop) shadow.tell(told.sound, told.at ?? 0);
      setSound(told.sound);
      // The lock screen goes back to the song that was on.
      if (!told.sound) latest.current.player.lendLockScreen?.(false);
    }
  };

  const { height } = useWindowDimensions(), y = useSharedValue(height);
  useEffect(() => { y.value = withTiming(visible ? 0 : height, { duration: 260 }); }, [visible, height, y]);
  const slide = useAnimatedStyle(() => ({ transform: [{ translateY: y.value }] }));
  const studio = useMemo(() => client.studio(place?.path), [client, place]), name = useFeature(sound?.feature ?? place?.feature)?.name ?? "this page";
  const stage = useMemo<Stage>(() => ({ able, sound, ask, dj, open: next => next ? show(next.feature, next.page, { go: next }) : seen(), tap: (feature, tap) => show(feature, tap.page, { tap: { feature, tap } }) }), [able, sound, ask, show, seen, dj]);
  useStageForSheets(stage);
  return <StageContext.Provider value={stage}>
    {children}
    {state !== "off" && <Animated.View pointerEvents={visible ? "auto" : "none"} accessibilityElementsHidden={!visible} importantForAccessibility={visible ? "auto" : "no-hide-descendants"} style={[StyleSheet.absoluteFill, s.layer, slide]}>
      <SafeAreaView edges={["top", "left", "right", "bottom"]} style={s.fill}>
        <Pressable accessibilityRole="button" accessibilityLabel={`Close ${name}`} onPress={hide} hitSlop={8} style={s.close}><ChevronDown size={28} color={c.text} /></Pressable>
        {state === "failed" ? <View style={s.middle}><Text style={s.text}>This page couldn’t open.</Text>
          <Pressable accessibilityRole="button" onPress={load} style={s.again}><Text style={s.againText}>Try again</Text></Pressable></View>
          : <WebView key={round} ref={view} source={studio} style={s.page} containerStyle={s.page} originWhitelist={[client.server]}
            onShouldStartLoadWithRequest={({ url }) => staysInside(client.server, url)} onMessage={event => hear(event.nativeEvent.data)}
            onError={() => { ready.current = false; setState("failed"); }} onHttpError={({ nativeEvent }) => { if (staysInside(client.server, nativeEvent.url)) { ready.current = false; setState("failed"); } }}
            onRenderProcessGone={load} onContentProcessDidTerminate={load}
            mediaPlaybackRequiresUserAction={false} allowsInlineMediaPlayback allowsBackForwardNavigationGestures={false} setSupportMultipleWindows={false}
            overScrollMode="never" textZoom={100} bounces={false} webviewDebuggingEnabled={__DEV__} />}
        {state === "loading" && <View pointerEvents="none" style={[StyleSheet.absoluteFill, s.middle]}><ActivityIndicator size="large" color={c.mint} /></View>}
      </SafeAreaView>
    </Animated.View>}
  </StageContext.Provider>;
}

/** What a plugin's page plays, in the dock, where the song usually is. */
export function SoundMini({ uri }: { uri(path: string): string }) {
  const { sound, ask, open } = useStage();
  if (!sound) return null;
  const Icon = sound.playing ? Pause : Play;
  return <View style={s.mini}>
    <Pressable accessibilityRole="button" accessibilityLabel={`Open ${sound.title}`} onPress={() => open()} style={s.info}>
      <Art size={44} radius={22} uri={sound.song?.art ? uri(sound.song.art) : undefined} />
      <View style={s.names}><Text numberOfLines={1} style={s.title}>{sound.song?.title ?? sound.title}</Text><Text numberOfLines={1} style={s.from}>{sound.title}</Text></View>
    </Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel={sound.playing ? "Pause" : "Play"} onPress={() => ask({ do: sound.playing ? "pause" : "play" })} style={s.button}><Icon size={26} color={c.text} fill={c.text} /></Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel={`Close ${sound.title}`} onPress={() => ask({ do: "close" })} style={s.button}><X size={22} color={c.muted} /></Pressable>
  </View>;
}

const s = themed(() => ({
  fill: { flex: 1 }, layer: { backgroundColor: c.bg }, page: { flex: 1, backgroundColor: c.bg },
  close: { width: 44, height: 40, marginLeft: 8, alignItems: "center", justifyContent: "center" },
  middle: { flex: 1, alignItems: "center", justifyContent: "center", gap: 16 }, text: { color: c.text, fontSize: 16, fontWeight: "600" },
  again: { minHeight: 44, paddingHorizontal: 22, borderRadius: 22, justifyContent: "center", backgroundColor: c.mint }, againText: { color: "#04140d", fontWeight: "700" },
  mini: { flexDirection: "row", alignItems: "center", marginHorizontal: 8, marginBottom: 6, marginTop: 2, borderRadius: 16, paddingLeft: 8, paddingRight: 4, paddingVertical: 8, backgroundColor: c.elevated },
  info: { flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 12 }, names: { flex: 1, minWidth: 0 },
  title: { color: c.text, fontSize: 15, fontWeight: "700" }, from: { color: c.muted, fontSize: 13, marginTop: 2 },
  button: { width: 44, height: 44, alignItems: "center", justifyContent: "center" },
}));
