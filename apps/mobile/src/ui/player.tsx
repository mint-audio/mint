import { HERE } from "../desktop/bridge";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, Platform, Pressable, StyleSheet, View } from "react-native";
import { Text } from "./text";
import { GestureDetector } from "react-native-gesture-handler";
import Reanimated, { Easing, useAnimatedStyle, useSharedValue, withTiming } from "react-native-reanimated";
import { useMiniFade, usePlayerSheet } from "./playerSheet";
import Slider from "@react-native-community/slider";
import { MonitorSpeaker, Pause, Play, type LucideIcon, Repeat, Repeat1, Shuffle, SkipBack, SkipForward, Music2 } from "./icons";
import { colors as c, styles as themed } from "./theme";
import { useLivePlayer } from "../navigation/live";
import { useHosted } from "../features/host/session";
import { useImports } from "../features/catalog/imports";
import { useLook } from "../hooks/useLook";
import { LikeButton } from "./likeButton";
import type { NativePlayer } from "../features/player/engine";
import { Image } from "expo-image";
import { skin } from "./looks";
import { Art, ArtistLine, HostLogo } from "./primitives";
import { CHORUS_COLOR, nextStart, type SongShape } from "../../../../packages/client/src/song-shape.ts";
import type { Client, Track } from "../types";

/** A 44 pt round icon button: muted at rest, mint with a dot when active. */
export function Transport({ icon: Icon, label, onPress, active, disabled, color, size = 20, fill, children }: {
  icon?: LucideIcon; label: string; onPress(): void; active?: boolean; disabled?: boolean; color?: string; size?: number; fill?: boolean;
  children?: React.ReactNode;
}) {
  const tint = color ?? (active ? c.mint : c.muted);
  return <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled, selected: active }}
    disabled={disabled} onPress={onPress} hitSlop={2}
    style={({ pressed }) => [transportStyles.transport, pressed && { backgroundColor: c.hover }, disabled && { opacity: 0.4 }]}>
    {Icon ? <Icon color={tint} fill={fill ? tint : "none"} size={size} strokeWidth={2} /> : children}
    {active && <View style={transportStyles.dot} />}
  </Pressable>;
}

/** Play or pause, or a spinner once a song has been loading long enough to notice. */
function PlayIcon({ p, size, color }: { p: NativePlayer; size: number; color: string }) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!p.loading) return;
    const timer = setTimeout(() => setSlow(true), 300);
    return () => { clearTimeout(timer); setSlow(false); };
  }, [p.loading]);
  if (p.loading && slow) return <ActivityIndicator size={size} color={color} />;
  const Icon = p.playing ? Pause : Play;
  return <Icon color={color} fill={color} size={size} strokeWidth={2} />;
}

export function PlayButton({ p, large }: { p: NativePlayer; large?: boolean }) {
  const box = large ? 72 : 40;
  return <Pressable accessibilityRole="button" accessibilityLabel={p.playing ? "Pause" : "Play"} accessibilityState={{ busy: p.loading, disabled: !p.current }} disabled={!p.current}
    onPress={p.toggle} style={({ pressed }) => [transportStyles.play, { width: box, height: box, borderRadius: box / 2 }, skin()?.play,
      pressed && { backgroundColor: c.mint, transform: [{ scale: 0.95 }] }, !p.current && { opacity: 0.4 }]}>
    <PlayIcon p={p} color={skin()?.playInk ?? c.bg} size={large ? 32 : 20} />
  </Pressable>;
}

/** Opens the device list. Green, with the device's name, whenever the music is playing somewhere other than this phone. */
export function DeviceButton({ p, onPress, named, size = 26, ink = c.text }: { p: NativePlayer; onPress(): void; named?: boolean; size?: number; ink?: string }) {
  const away = p.device;
  return <Pressable accessibilityRole="button" accessibilityLabel={away ? `Playing on ${away.name}. Change device` : `Playing on this ${HERE}. Change device`}
    onPress={onPress} style={({ pressed }) => [transportStyles.device, pressed && { opacity: 0.6 }]}>
    <MonitorSpeaker size={size} color={away ? c.mint : ink} strokeWidth={away ? 2.4 : 2} />
    {named && away && <Text numberOfLines={1} style={[transportStyles.onText, { fontSize: 14 }]}>{away.name}</Text>}
  </Pressable>;
}

export function clock(seconds: number) {
  const whole = Math.max(0, Math.floor(seconds));
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
}

/** Android draws the slider's line this far in from its sides; iOS keeps 2. */
const INSET = Platform.OS === "android" ? 16 : 2;

/** Stacked seek bar: white fill and thumb, elapsed left and time remaining right, like the web phone player. If asked for in Settings, the part still to come shows the song's parts in colour. */
export function SeekControl({ p, shape }: { p: NativePlayer; shape?: SongShape | null }) {
  const { look } = useLook(), known = p.duration ? shape : null;
  const bands = look.songParts && known?.bands || [], jump = look.chorusButton && known?.jump;
  const [draft, setDraft] = useState<number>();
  const shown = draft ?? p.position;
  return <View>
    {bands.length > 0 && <View pointerEvents="none" style={transportStyles.map}>
      {bands.map(({ from, to, color }, i) => <View key={i} style={{ position: "absolute", top: 0, bottom: 0, left: `${from * 100}%`, width: `${(to - from) * 100}%`, backgroundColor: color }} />)}
    </View>}
    <Slider accessibilityLabel="Seek" disabled={!p.duration} style={transportStyles.slider}
      minimumTrackTintColor={c.text} maximumTrackTintColor={bands.length ? "transparent" : c.line} thumbTintColor={c.text}
      value={Math.min(shown, p.duration || shown)} maximumValue={p.duration || 1}
      onSlidingStart={setDraft} onValueChange={value => { if (draft === undefined) return; setDraft(value); p.preview?.(value); }}
      onSlidingComplete={value => { p.preview?.(null); p.seek(value); setDraft(undefined); }} />
    <View style={transportStyles.times}>
      <Text style={transportStyles.time}>{clock(shown)}</Text>
      {jump && <Pressable accessibilityRole="button" accessibilityLabel={`Skip to the ${jump.label.toLowerCase()}`} hitSlop={{ top: 6, bottom: 10, left: 16, right: 16 }}
        onPress={() => p.seek(nextStart(jump.starts, p.position))} style={({ pressed }) => pressed && { opacity: 0.6 }}>
        <Text style={[transportStyles.time, transportStyles.chorus]}>{jump.label}</Text>
      </Pressable>}
      <Text style={transportStyles.time}>{p.loading ? "Loading…" : p.duration ? `-${clock(p.duration - shown)}` : "–:––"}</Text>
    </View>
  </View>;
}

export const transportStyles = themed(() => ({
  device: { height: 48, minWidth: 44, flexShrink: 1, paddingHorizontal: 8, flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 8 },
  onText: { color: c.mint, fontWeight: "700", flexShrink: 1 },
  transport: { width: 52, height: 52, borderRadius: 26, alignItems: "center", justifyContent: "center" },
  dot: { position: "absolute", bottom: 4, width: 4, height: 4, borderRadius: 2, backgroundColor: c.mint },
  play: { backgroundColor: c.text, alignItems: "center", justifyContent: "center" },
  controls: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", marginHorizontal: -10 },
  slider: { height: 24, marginHorizontal: -6 },
  map: { position: "absolute", top: 10, height: 4, left: INSET - 6, right: INSET - 6, borderRadius: 2, overflow: "hidden", opacity: 0.6 },
  chorus: { color: CHORUS_COLOR, fontWeight: "700" },
  times: { flexDirection: "row", justifyContent: "space-between" },
  time: { color: c.muted, fontSize: 12, fontVariant: ["tabular-nums"] },
}));

/** Shuffle · previous · play · next · repeat, as the web's expanded PlaybackControls. */
export function PlaybackControls({ p }: { p: NativePlayer }) {
  const disabled = !p.current;
  return <View style={transportStyles.controls}>
    <Transport icon={Shuffle} label={p.shuffle ? "Shuffle on" : "Shuffle off"} active={p.shuffle} size={26} disabled={disabled}
      onPress={() => p.configure({ shuffle: !p.shuffle })} />
    <Transport icon={SkipBack} label="Previous track" disabled={disabled} onPress={p.previous} color={c.text} size={34} fill />
    <PlayButton p={p} large />
    <Transport icon={SkipForward} label="Next track" disabled={disabled} onPress={p.next} color={c.text} size={34} fill />
    <Transport icon={p.repeat === 1 ? Repeat1 : Repeat} label={["Repeat off", "Repeat one", "Repeat all"][p.repeat]}
      active={p.repeat > 0} size={26} disabled={disabled} onPress={() => p.configure({ repeat: (p.repeat + 1) % 3 })} />
  </View>;
}

export function MiniPlayer({ p, client, liked, like, expand, openDevices }: {
  p: NativePlayer; client: Client; liked: Set<string>; like(track: Track): void;
  expand(section?: "queue" | "host"): void; openDevices(): void;
}) {
  const track = p.current, host = useHosted();
  const sheet = usePlayerSheet();
  const shift = useSharedValue(0);
  const latest = useRef(p);
  latest.current = p;
  const skip = useCallback((forward: boolean) => { if (forward) latest.current.next(); else latest.current.previous(); }, []);
  // Depends only on stable values: rebuilding the gesture mid-drag would cancel it.
  const { miniGesture } = sheet;
  const gesture = useMemo(() => miniGesture(skip, shift), [miniGesture, skip, shift]);
  const fade = useMiniFade();
  const slide = useAnimatedStyle(() => ({ transform: [{ translateX: shift.value }] }));
  const on = !!track && liked.has(track.id);
  // A song that is still on its way shows here until it starts. What plays now plays on.
  const { waiting } = useImports();
  const shown = track ?? waiting;
  const art = shown?.thumb ? client.url(shown.thumb) : undefined;
  const look = skin(), ink = look?.ink ?? c.text, quiet = look ? { color: look.quiet ?? c.muted } : null;
  return <Reanimated.View style={[miniPlayerStyles.wrap, fade]}>
    <GestureDetector gesture={gesture}><View collapsable={false} style={[miniPlayerStyles.card, look?.mini]}>
      {art && !look && <Image source={art} blurRadius={40} contentFit="cover" style={[StyleSheet.absoluteFill, { transform: [{ scale: 1.6 }] }]} />}
      {!look && <View style={[StyleSheet.absoluteFill, { backgroundColor: art ? "rgba(22,26,28,0.62)" : c.elevated }]} />}
      <Reanimated.View style={[miniPlayerStyles.info, slide]}>
        <Pressable accessibilityRole="button" accessibilityLabel={track ? "Expand player" : "Nothing playing"}
          accessibilityHint={track ? `Now playing: ${track.title}. Swipe left or right to change song.` : undefined}
          disabled={!track} onPress={() => { if (Date.now() - sheet.dragged.value > 250) expand(); }} style={miniPlayerStyles.info}>
          {shown ? <Art size={44} radius={8} uri={art} /> : <View style={miniPlayerStyles.empty}><Music2 size={20} color={c.muted} /></View>}
          <View style={miniPlayerStyles.text}>
            <Text numberOfLines={1} style={[miniPlayerStyles.title, { color: ink }]}>{shown?.title ?? "Nothing playing"}</Text>
            {waiting && track ? <Text numberOfLines={1} style={[miniPlayerStyles.artist, { color: c.mint, fontWeight: "700" }]}>Next: {waiting.title}</Text>
              : p.device ? <Text numberOfLines={1} style={[miniPlayerStyles.artist, { color: c.mint, fontWeight: "700" }]}>Playing on {p.device.name}</Text>
              : <ArtistLine explicit={track?.explicit} style={[miniPlayerStyles.artist, quiet]}>{track ? track.artist || track.album || "Unknown artist" : waiting ? waiting.artist || "Starting…" : "Choose a song to start"}</ArtistLine>}
          </View>
        </Pressable>
      </Reanimated.View>
      {track ? <View style={miniPlayerStyles.controls}>
        <DeviceButton p={p} onPress={openDevices} size={24} ink={ink} />
        <LikeButton on={on} label={on ? `Remove ${track.title} from Liked Songs` : `Save ${track.title} to Liked Songs`}
          onPress={() => like(track)} color={ink} style={transportStyles.device} />
        <Pressable accessibilityRole="button" accessibilityLabel={p.playing ? "Pause" : "Play"} accessibilityState={{ busy: p.loading }} onPress={p.toggle} hitSlop={4}
          style={({ pressed }) => [transportStyles.device, pressed && { opacity: 0.6 }]}>
          <PlayIcon p={p} color={ink} size={28} />
        </Pressable>
      </View> : host && <Transport label={`Start ${host.name}`} onPress={() => expand("host")}><HostLogo size={26} color={c.mint} /></Transport>}
      {waiting ? <WaitingBar key={waiting.videoId} title={waiting.title} /> : track && <Progress />}
    </View></GestureDetector>
  </Reanimated.View>;
}

/** Fast at first and never quite full: how long a song takes isn't known. */
function WaitingBar({ title }: { title: string }) {
  const filled = useSharedValue(4);
  useEffect(() => { filled.value = withTiming(94, { duration: 15_000, easing: Easing.bezier(0.1, 0.75, 0.3, 1) }); }, [filled]);
  const fill = useAnimatedStyle(() => ({ width: `${filled.value}%` }));
  return <View accessibilityRole="progressbar" accessibilityLabel={`Loading ${title}`} pointerEvents="none" style={miniPlayerStyles.track}>
    <Reanimated.View style={[miniPlayerStyles.fill, { backgroundColor: c.mint }, fill]} /></View>;
}

/** The only part of the mini player that follows the song as it plays. */
function Progress() {
  const p = useLivePlayer();
  const progress = p.duration > 0 ? Math.min(100, Math.max(0, p.position / p.duration * 100)) : 0;
  return <View pointerEvents="none" style={miniPlayerStyles.track}><View style={[miniPlayerStyles.fill, { width: `${progress}%` }, skin() && { backgroundColor: c.mint }]} /></View>;
}

export const miniPlayerStyles = themed(() => ({
  wrap: { paddingHorizontal: 8, paddingBottom: 6, paddingTop: 2 },
  card: { flexDirection: "row", alignItems: "center", gap: 4, overflow: "hidden", borderRadius: 16, paddingLeft: 8, paddingRight: 4, paddingVertical: 8,
    borderWidth: StyleSheet.hairlineWidth, borderColor: "rgba(255,255,255,0.08)",
    shadowColor: "#000", shadowOpacity: 0.45, shadowRadius: 18, shadowOffset: { width: 0, height: 8 }, elevation: 10 },
  info: { flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 12 },
  empty: { width: 44, height: 44, borderRadius: 8, backgroundColor: c.hover, alignItems: "center", justifyContent: "center" },
  text: { flex: 1, minWidth: 0 },
  title: { color: c.text, fontSize: 15, fontWeight: "700" },
  artist: { color: "rgba(244,246,241,0.7)", fontSize: 13, marginTop: 2 },
  controls: { flexDirection: "row", alignItems: "center" },
  track: { position: "absolute", left: 12, right: 12, bottom: 0, height: 2, borderRadius: 1, backgroundColor: "rgba(255,255,255,0.15)" },
  fill: { height: 2, borderRadius: 1, backgroundColor: c.text },
}));
