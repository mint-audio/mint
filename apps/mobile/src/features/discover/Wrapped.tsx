// Mint Wrapped on the phone, and the numbers of "Your listening". Both are made from the web's report and slides.
import React, { useEffect, useMemo, useState } from "react";
import { Animated, BackHandler, Easing, Pressable, Share, StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import { Image } from "expo-image";
import Slider from "@react-native-community/slider";
import { LinearGradient } from "expo-linear-gradient";
import { skin } from "../../ui/looks";
import { ChevronRight, Gift, ListMusic, Share2, Volume2, VolumeX, X } from "../../ui/icons";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { artworkUrl, buildSlides, freshWrapped, recapStats, shareText, type WrappedDelivery, type WrappedReport } from "@mint/client/wrapped";
import { useReduceMotion } from "../../hooks/useReduceMotion";
import { useLivePlayer } from "../../navigation/live";
import { usePage } from "../../hooks/useRequest";
import { CoverCard, Shelf, type Props } from "../../ui/cards";
import { useSheet } from "../../ui/sheets";
import { colors as c, styles as themed } from "../../ui/theme";
import type { NativePlayer } from "../player/engine";
import { useSlideSong } from "./useSlideSong";

const SLIDE_MS = 7000;
/** With this, letting go after holding a slide doesn't also turn it. */
const rest = () => {};

/** Opens the latest Wrapped. Home shows it while it is new, "Your listening" always. */
export function WrappedBanner({ screen, always }: Props & { always?: boolean }) {
  const wrapped = usePage<{ wrapped: WrappedDelivery | null }>(screen.client, "/api/wrapped").data?.wrapped;
  const open = useSheet();
  if (!wrapped || (!always && !freshWrapped(wrapped))) return null;
  return <Pressable accessibilityRole="button" accessibilityLabel={`Your ${wrapped.year} Wrapped is ready`} style={({ pressed }) => [w.banner, skin()?.face, pressed && { opacity: 0.85 }]}
    onPress={() => open(close => <WrappedStory screen={screen} wrapped={wrapped} close={close} />)}>
    {!skin() && <LinearGradient colors={["#3b0f6b", "#b14cff", "#ff7a1a"]} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={StyleSheet.absoluteFill} />}
    <View><Gift size={30} color={skin()?.faceText.color ?? "#fff"} /></View>
    <View style={{ flex: 1 }}>
      <Text style={[w.bannerTitle, skin()?.faceText]}>Your {wrapped.year} Wrapped is ready</Text>
      <Text style={[w.bannerText, skin()?.faceText]}>See how you listened and share it.</Text>
    </View>
    <View><ChevronRight size={22} color={skin()?.faceText.color ?? "#fff"} /></View>
  </Pressable>;
}

/** Wrapped's slides over the whole app. Tap the right side to go on and the left to go back; hold to pause. */
export function WrappedStory({ screen, wrapped, close }: Props & { wrapped: WrappedDelivery; close(): void }) {
  const insets = useSafeAreaInsets();
  const slides = useMemo(() => buildSlides(wrapped.data), [wrapped]);
  const [index, setIndex] = useState(0);
  const [held, setHeld] = useState(false);
  const [muted, setMuted] = useState(false);
  const still = useReduceMotion();
  const [time] = useState(() => new Animated.Value(0));
  const last = index === slides.length - 1;
  const go = (step: number) => setIndex(now => Math.min(slides.length - 1, Math.max(0, now + step)));
  useEffect(() => {
    const back = BackHandler.addEventListener("hardwareBackPress", () => { close(); return true; });
    return () => back.remove();
  }, []);
  useEffect(() => { time.setValue(0); }, [time, index]);
  useEffect(() => {
    if (still || held || last) return;
    let from = 0;
    time.stopAnimation(value => { from = value; });
    const run = Animated.timing(time, { toValue: 1, duration: SLIDE_MS * (1 - from), easing: Easing.linear, useNativeDriver: false });
    run.start(({ finished }) => { if (finished) go(1); });
    return () => run.stop();
  }, [time, index, still, held, last]);
  const slide = slides[index]!, { theme } = slide;
  // The player's own volume, so turning it up or down here stays that way.
  const player = useLivePlayer() as NativePlayer;
  useSlideSong(screen, slide.audio, muted || held, player.volume);
  const art = slide.art && screen.client.url(slide.art);
  return <View accessibilityViewIsModal style={[StyleSheet.absoluteFill, { zIndex: 50, elevation: 50 }]}>
    <LinearGradient colors={[theme.from, theme.to]} style={StyleSheet.absoluteFill} />
    {!!art && <Image source={art} blurRadius={50} contentFit="cover" style={[StyleSheet.absoluteFill, { opacity: 0.3 }]} />}
    <View pointerEvents="none" style={[w.slide, { paddingTop: insets.top + 84, paddingBottom: insets.bottom + 96 }]}>
      {!!slide.kicker && <Text style={[w.kicker, { color: theme.accent }]}>{slide.kicker}</Text>}
      {!!art && <Image source={art} contentFit="cover" style={w.art} />}
      {!!slide.big && <View>
        <Text adjustsFontSizeToFit numberOfLines={1} style={w.big}>{slide.big}</Text>
        {!!slide.bigLabel && <Text style={[w.bigLabel, { color: theme.accent }]}>{slide.bigLabel}</Text>}
      </View>}
      {!!slide.headline && <Text accessibilityRole="header" adjustsFontSizeToFit numberOfLines={3} style={w.headline}>{slide.headline}</Text>}
      {!!slide.body && <Text style={w.body}>{slide.body}</Text>}
      {slide.rows?.map(row => <View key={row.rank} style={w.row}>
        <Text style={[w.rank, { color: theme.accent }]}>{row.rank}</Text>
        {!!row.art && <Image source={screen.client.url(row.art)} contentFit="cover" style={w.rowArt} />}
        <View style={{ flex: 1 }}>
          <Text numberOfLines={1} style={w.rowTitle}>{row.title}</Text>
          {!!row.subtitle && <Text numberOfLines={1} style={w.rowText}>{row.subtitle}</Text>}
        </View>
      </View>)}
    </View>
    <View style={[StyleSheet.absoluteFill, { flexDirection: "row" }]}>
      <Pressable accessibilityRole="button" accessibilityLabel="Previous slide" disabled={!index} style={{ flex: 1 }} onPressIn={() => setHeld(true)} onPressOut={() => setHeld(false)} onLongPress={rest} onPress={() => go(-1)} />
      <Pressable accessibilityRole="button" accessibilityLabel="Next slide" disabled={last} style={{ flex: 2 }} onPressIn={() => setHeld(true)} onPressOut={() => setHeld(false)} onLongPress={rest} onPress={() => go(1)} />
    </View>
    <View pointerEvents="none" style={[w.progress, { top: insets.top + 8 }]}>
      {slides.map((item, at) => <View key={item.id} style={w.bar}>
        <Animated.View style={[w.done, { width: at < index || (at === index && (last || still)) ? "100%" : at > index ? "0%" : time.interpolate({ inputRange: [0, 1], outputRange: ["0%", "100%"] }) }]} />
      </View>)}
    </View>
    <View style={[w.volume, { top: insets.top + 22 }]}>
      <Slider accessibilityLabel="Volume" style={{ flex: 1, height: 44 }} value={muted ? 0 : player.volume} maximumValue={100} step={1}
        minimumTrackTintColor="#fff" maximumTrackTintColor="rgba(255,255,255,0.35)" thumbTintColor="#fff"
        onValueChange={volume => { setMuted(false); player.configure({ volume }); }} />
    </View>
    <Pressable accessibilityRole="button" accessibilityLabel={muted ? "Turn sound on" : "Mute sound"} onPress={() => setMuted(!muted)} style={[w.round, { position: "absolute", right: 64, top: insets.top + 22 }]}>
      {muted || !player.volume ? <VolumeX size={20} color="#fff" /> : <Volume2 size={20} color="#fff" />}</Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel="Close Wrapped" onPress={close} style={[w.round, { position: "absolute", right: 12, top: insets.top + 22 }]}><X size={22} color="#fff" /></Pressable>
    <View pointerEvents="box-none" style={[w.actions, { bottom: insets.bottom + 20 }]}>
      <Pressable accessibilityRole="button" style={[w.action, { backgroundColor: "#fff" }]} onPress={() => void Share.share({ message: shareText(wrapped.data) }).catch(() => {})}>
        <Share2 size={18} color="#000" /><Text style={[w.actionText, { color: "#000" }]}>Share</Text></Pressable>
      {last && !!wrapped.playlistId && <Pressable accessibilityRole="button" style={w.action}
        onPress={() => { close(); screen.go({ kind: "playlist", id: wrapped.playlistId!, title: `Your Top Songs ${wrapped.year}` }); }}>
        <ListMusic size={18} color="#fff" /><Text style={w.actionText}>Playlist</Text></Pressable>}
    </View>
  </View>;
}

const STATS = [["#e0408f", "#8b3df0"], ["#8b3df0", "#2f5df4"], ["#f0562e", "#d9307f"]] as const;

/** The numbers and artists of a month or year, above the top songs. */
export function RecapStory({ screen, report }: Props & { report?: WrappedReport | null }) {
  return <>
    {report && <>
      <View style={w.stats}>{recapStats(report).map(({ value, label }, i) => <LinearGradient key={label} colors={STATS[i]!} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={w.stat}>
        <Text numberOfLines={1} adjustsFontSizeToFit style={w.value}>{value}</Text>
        <Text numberOfLines={1} style={w.label}>{label}</Text>
      </LinearGradient>)}</View>
      {!!report.topArtists.length && <View style={{ marginTop: -16, paddingHorizontal: 4 }}><Shelf title="Top artists">
        {report.topArtists.map(artist => <CoverCard key={artist.name} round title={artist.name} subtitle={artist.plays === 1 ? "1 play" : `${artist.plays} plays`}
          uri={screen.client.url(`${artworkUrl(artist.trackId)}?variant=artist`)} onPress={() => { if (artist.id) screen.go({ kind: "artist", id: artist.id, title: artist.name }); }} />)}
      </Shelf></View>}
      {!!report.topSongs.length && <Text accessibilityRole="header" style={w.heading}>Top songs</Text>}
    </>}
  </>;
}

const w = themed(() => ({
  banner: { flexDirection: "row", alignItems: "center", gap: 14, minHeight: 84, padding: 18, marginBottom: 16, borderRadius: 24, overflow: "hidden" },
  bannerTitle: { color: "#fff", fontSize: 19, fontWeight: "900", letterSpacing: -0.4 },
  bannerText: { color: "rgba(255,255,255,0.88)", fontSize: 14, fontWeight: "500", marginTop: 2 },
  slide: { flex: 1, justifyContent: "center", gap: 14, paddingHorizontal: 28 },
  kicker: { fontSize: 18, fontWeight: "800" },
  art: { width: 230, height: 230, borderRadius: 18 },
  big: { color: "#fff", fontSize: 92, lineHeight: 100, fontWeight: "900", letterSpacing: -3 },
  bigLabel: { fontSize: 24, fontWeight: "800" },
  headline: { color: "#fff", fontSize: 44, lineHeight: 49, fontWeight: "900", letterSpacing: -1.2 },
  body: { color: "rgba(255,255,255,0.92)", fontSize: 18, lineHeight: 26, fontWeight: "500" },
  row: { flexDirection: "row", alignItems: "center", gap: 12 },
  rank: { width: 26, fontSize: 24, fontWeight: "900" },
  rowArt: { width: 48, height: 48, borderRadius: 8 },
  rowTitle: { color: "#fff", fontSize: 18, fontWeight: "800" },
  rowText: { color: "rgba(255,255,255,0.8)", fontSize: 14, marginTop: 1 },
  progress: { position: "absolute", left: 12, right: 12, flexDirection: "row", gap: 4 },
  bar: { flex: 1, height: 4, borderRadius: 2, overflow: "hidden", backgroundColor: "rgba(255,255,255,0.3)" },
  done: { height: 4, backgroundColor: "#fff" },
  volume: { position: "absolute", right: 116, width: 124, height: 44, borderRadius: 22, paddingHorizontal: 8, justifyContent: "center", flexDirection: "row", alignItems: "center", backgroundColor: "rgba(0,0,0,0.3)" },
  round: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center", backgroundColor: "rgba(0,0,0,0.3)" },
  actions: { position: "absolute", left: 20, right: 20, flexDirection: "row", gap: 10 },
  action: { flexDirection: "row", alignItems: "center", gap: 8, height: 46, paddingHorizontal: 20, borderRadius: 23, backgroundColor: "rgba(0,0,0,0.35)" },
  actionText: { color: "#fff", fontSize: 15, fontWeight: "800" },
  stats: { flexDirection: "row", gap: 8 },
  stat: { flex: 1, borderRadius: 18, paddingVertical: 14, paddingHorizontal: 14 },
  value: { color: "#fff", fontSize: 28, fontWeight: "900", letterSpacing: -0.8 },
  label: { color: "rgba(255,255,255,0.88)", fontSize: 13, fontWeight: "600" },
  heading: { color: c.text, fontSize: 22, fontWeight: "800", letterSpacing: -0.5, marginTop: 8 },
}));
