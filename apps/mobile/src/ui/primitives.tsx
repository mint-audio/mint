import React, { useEffect, useState, type ReactNode } from "react";
import { type StyleProp, type TextStyle, StyleSheet, View, Pressable, ActivityIndicator } from "react-native";
import { Text, TextInput } from "./text";
import { Image } from "expo-image";
import { Heart, Music2, User, Play, Search, X } from "./icons";
import { LinearGradient } from "expo-linear-gradient";
import { colors, colors as c, styles as themed, tint, worn } from "./theme";
import { coverUrl, skin } from "./looks";
import { LIKED_COLORS } from "@mint/client/home";
import { creditedArtists } from "@mint/client/playback";
import type { Track } from "../types";
import { pictureAgain } from "@mint/client/picture";
import { alsoLabel, alsoOf, bestAlso, type Also } from "@mint/client/plugin-links";
import Ionicons from "@expo/vector-icons/Ionicons";
import Svg, { Circle, Path } from "react-native-svg";

/** Square artwork on the web's elevated tile with a faint note while it loads or when it is missing. */
export function Art({ uri: from, size, round, radius = 6 }: { uri?: string | null; size: number; round?: boolean; radius?: number }) {
  const [failed, setFailed] = useState({ uri: "", times: 0, waiting: false });
  const uri = from && coverUrl(from), missing = failed.waiting && failed.uri === uri;
  // One that may come later is asked for again a few times.
  useEffect(() => {
    const wait = missing && from ? pictureAgain(from, failed.times) : null;
    if (wait === null) return;
    const timer = setTimeout(() => setFailed(old => ({ ...old, waiting: false })), wait);
    return () => clearTimeout(timer);
  }, [from, missing, failed.times]);
  const Placeholder = round ? User : Music2;
  return <View style={{ width: size, height: size, borderRadius: round ? size / 2 : radius * worn().roundness, backgroundColor: colors.elevated,
    overflow: "hidden", alignItems: "center", justifyContent: "center" }}>
    <Placeholder color={colors.faint} size={Math.round(size / 3)} strokeWidth={2} />
    {!!uri && !missing && <Image source={uri} recyclingKey={uri} pointerEvents="none" style={StyleSheet.absoluteFill}
      transition={160} cachePolicy="memory-disk" onError={() => setFailed(old => ({ uri, times: old.uri === uri ? old.times + 1 : 1, waiting: true }))} />}
  </View>;
}

/** A playlist's cover from `coverUrls`: four albums in a square, or one picture. */
export function PlaylistArt({ uris, size, radius }: { uris: string[]; size: number; radius?: number }) {
  if (uris.length < 4) return <Art uri={uris[0]} size={size} radius={radius} />;
  return <View style={{ width: size, height: size, borderRadius: (radius ?? 6) * worn().roundness, overflow: "hidden", flexDirection: "row", flexWrap: "wrap" }}>
    {uris.slice(0, 4).map(uri => <Art key={uri} uri={uri} size={size / 2} radius={0} />)}
  </View>;
}

/** Liked Songs' gradient sleeve, or the tile's artwork. */
export function TileArt({ uri, uris, size, liked, round, radius = 8 }: { uri?: string; /** Four albums, for a playlist. */ uris?: string[]; size: number; liked?: boolean; round?: boolean; radius?: number }) {
  if (liked) return <LinearGradient colors={skin() ? [c.mint, c.mint] : LIKED_COLORS} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }}
    style={{ width: size, height: size, borderRadius: radius * worn().roundness, alignItems: "center", justifyContent: "center" }}>
    <Heart color={skin() ? c.ink : c.text} fill={skin() ? c.ink : c.text} size={Math.round(size * 0.4)} />
  </LinearGradient>;
  if (uris) return <PlaylistArt uris={uris} size={size} radius={radius} />;
  return <Art uri={uri} size={size} round={round} radius={radius} />;
}

export function Button({ label, spoken, onPress, primary, disabled }: {
  label: string; /** For screen readers, when the label needs what is around it. */ spoken?: string; onPress(): void; primary?: boolean; disabled?: boolean;
}) {
  return <Pressable accessibilityRole="button" accessibilityLabel={spoken} accessibilityState={{ disabled }} disabled={disabled} onPress={onPress}
    style={({ pressed }) => [buttonStyles.button, !primary && skin()?.face, primary && { backgroundColor: colors.mint }, pressed && buttonStyles.pressed, disabled && { opacity: 0.45 }]}>
    <Text style={{ fontSize: 15, fontWeight: "700", color: primary ? colors.ink : colors.text, textAlign: "center", ...!primary && skin()?.faceText }}>{label}</Text>
  </Pressable>;
}

export const buttonStyles = themed(() => ({
  pressed: { opacity: 0.65, transform: [{ scale: 0.97 }] },
  button: { backgroundColor: colors.raised, minHeight: 48, borderRadius: 26, alignItems: "center",
    paddingHorizontal: 18, paddingVertical: 12, justifyContent: "center" },
}));

export type IconName = React.ComponentProps<typeof Ionicons>["name"];

export function IconButton({ name, label, onPress, color = colors.text, size = 24 }: {
  name: IconName; label: string; onPress(): void; color?: string; size?: number;
}) {
  return <Pressable accessibilityRole="button" accessibilityLabel={label} onPress={onPress}
    style={({ pressed }) => [iconButtonStyles.icon, pressed && iconButtonStyles.pressed]}>
    <Ionicons name={name} size={size} color={color} />
  </Pressable>;
}

export const iconButtonStyles = themed(() => ({
  icon: { width: 46, height: 46, alignItems: "center", justifyContent: "center" },
  pressed: { opacity: 0.65, transform: [{ scale: 0.97 }] },
}));

export function Chip({ label, active, onPress }: { label: string; active?: boolean; onPress(): void }) {
  return <Pressable accessibilityRole="button" accessibilityState={{ selected: !!active }} onPress={onPress}
    style={({ pressed }) => [chipStyles.chip, active && { backgroundColor: c.mint }, pressed && { opacity: 0.7 }]}>
    <Text style={{ color: active ? c.ink : c.text, fontWeight: "600" }}>{label}</Text>
  </Pressable>;
}

export const chipStyles = themed(() => ({
  chip: { backgroundColor: c.raised, borderRadius: 24, minHeight: 44, justifyContent: "center", paddingHorizontal: 14 },
}));

export function Field({ label, value, change, max = 200, numeric, multiline }: {
  label: string; value: string; change(value: string): void; max?: number; numeric?: boolean; multiline?: boolean;
}) {
  return <TextInput style={fieldStyles.input} accessibilityLabel={label} placeholder={label} placeholderTextColor={c.muted}
    keyboardType={numeric ? "decimal-pad" : "default"} autoCapitalize="none" multiline={multiline}
    value={value} onChangeText={change} maxLength={max} />;
}

export const fieldStyles = themed(() => ({
  input: { backgroundColor: c.raised, color: c.text, borderRadius: 12, padding: 12, fontSize: 16, minHeight: 48 },
}));

export function MintMark({ size = 28 }: { size?: number }) {
  return <Svg width={size} height={size} viewBox="0 0 32 32">
    <Circle cx={16} cy={16} r={16} fill={c.mint} />
    <Path d="M9 21.5c0-6.6 4.6-11.2 14-11.5-.2 9.4-4.9 14-11.5 14-.9 0-1.7-.1-2.5-.3Z" fill={c.ink} />
    <Path d="M9.5 22.5 17 15" stroke={c.mint} strokeWidth={1.6} strokeLinecap="round" />
  </Svg>;
}

/** A small tag where another source also has a song or an album, such as "Lossless in CloudBox", as on the web. */
export function AlsoMark({ also }: { also?: readonly Also[] | null }) {
  // Lists here are read as the server sends them; what makes no sense is left out.
  const known = alsoOf(also), best = bestAlso(known);
  return best && <Text allowFontScaling={false} numberOfLines={1} accessibilityLabel={known.map(alsoLabel).join(", ")} style={explicitStyles.also}>{alsoLabel(best)}</Text>;
}

/** Each credited artist by name, and a press on one opens their page. */
export function ArtistNames({ track, go, style }: { track: Pick<Track, "artist" | "artistId" | "artistIds">; go(route: { kind: "artist"; id: string; title: string }): void; style?: StyleProp<TextStyle> }) {
  return <>{creditedArtists(track).map(({ name, id }, index) => <React.Fragment key={`${index}:${id}`}>
    {index > 0 && ", "}<Text accessibilityRole="link" style={style} onPress={() => go({ kind: "artist", id, title: name })}>{name}</Text>
  </React.Fragment>)}</>;
}

/** A song's artist, after a small E when the song is explicit and the tag of another source that has it. */
export function ArtistLine({ explicit, also, style, children, onPress }: {
  explicit?: boolean; /** Other sources that have the song. */ also?: readonly Also[] | null; style: StyleProp<TextStyle>; children: ReactNode; onPress?(): void;
}) {
  const marked = explicit || !!alsoOf(also).length;
  const name = <Text numberOfLines={1} onPress={onPress} style={[style, marked && { flexShrink: 1 }]}>{children}</Text>;
  return marked ? <View style={explicitStyles.line}>
    {explicit && <View accessible accessibilityLabel="Explicit" style={explicitStyles.mark}><Text allowFontScaling={false} style={explicitStyles.letter}>E</Text></View>}
    <AlsoMark also={also} />
    {name}
  </View> : name;
}

const explicitStyles = themed(() => ({
  line: { flexDirection: "row", alignItems: "center", gap: 5, flexShrink: 1 },
  mark: { width: 14, height: 14, borderRadius: 3, backgroundColor: c.muted, alignItems: "center", justifyContent: "center" },
  letter: { color: c.bg, fontSize: 9, lineHeight: 12, fontWeight: "800" },
  also: { flexShrink: 0, color: c.muted, fontSize: 10, lineHeight: 13, fontWeight: "800", borderWidth: 1, borderColor: c.muted, borderRadius: 3, paddingHorizontal: 3 },
}));

/** Mint's sign for whoever hosts the music, as in apps/web/src/components/app/host/host-ui.tsx. */
export function HostLogo({ size = 24, color = "currentColor" }: { size?: number; color?: string }) {
  return <Svg width={size} height={size} viewBox="0 0 24 24" fill="none">
    <Path d="M12 3.2c3.2 0 5.1 1.4 6.4 3.3 1.5 2.2 2.6 3.6 1.6 6.3-.9 2.5-2.6 4.8-5.6 5.4-2.4.5-4.1-.2-5.6-1.4-1.8-1.5-3.7-2.8-3.4-5.6.3-3 2.2-5 4-6.4 1-.8 1.8-1.6 2.6-1.6Z"
      stroke={color} strokeWidth={2.6} strokeLinejoin="round" />
  </Svg>;
}

/** The round mint play button on covers. */
export function PlayFab({ label, onPress, pending, small, style }: {
  label: string; onPress(): void; pending?: boolean; small?: boolean; style?: object;
}) {
  const box = small ? 36 : 48;
  return <Pressable accessibilityRole="button" accessibilityLabel={pending ? `Preparing ${label}` : `Play ${label}`}
    onPress={onPress} disabled={pending} hitSlop={4}
    style={({ pressed }) => [playFabStyles.fab, { width: box, height: box, borderRadius: box / 2 }, pressed && { transform: [{ scale: 0.95 }], backgroundColor: c.mintStrong }, style]}>
    {pending ? <ActivityIndicator color={c.ink} size="small" />
      : <Play color={c.ink} fill={c.ink} size={small ? 16 : 20} style={{ marginLeft: 2 }} />}
  </Pressable>;
}

export const playFabStyles = themed(() => ({
  fab: { backgroundColor: c.mint, alignItems: "center", justifyContent: "center",
    shadowColor: "#000", shadowOpacity: 0.38, shadowRadius: 28, shadowOffset: { width: 0, height: 20 }, elevation: 10 },
}));

export function SearchField({ value, onChange, onSubmit }: { value: string; onChange(text: string): void; onSubmit(): void }) {
  const [focused, setFocused] = useState(false);
  return <View style={[searchFieldStyles.field, focused && { borderColor: c.mint }]}>
    <Search size={20} color={c.muted} />
    <TextInput style={searchFieldStyles.input} value={value} onChangeText={onChange} placeholder="Songs, artists or albums"
      accessibilityLabel="Search music" placeholderTextColor={c.muted} autoCorrect={false} maxLength={100}
      returnKeyType="search" onSubmitEditing={onSubmit} onFocus={() => setFocused(true)} onBlur={() => setFocused(false)} />
    {!!value && <Pressable accessibilityRole="button" accessibilityLabel="Clear search" onPress={() => onChange("")} hitSlop={8} style={searchFieldStyles.clear}>
      <X size={18} color={c.muted} />
    </Pressable>}
  </View>;
}

const searchFieldStyles = themed(() => ({
  field: { flexDirection: "row", alignItems: "center", gap: 12, height: 56, borderRadius: 28, paddingLeft: 18, paddingRight: 8,
    marginHorizontal: 20, marginBottom: 20, backgroundColor: tint(0.14), borderWidth: 2, borderColor: skin() ? c.line : "transparent" },
  input: { flex: 1, minWidth: 0, color: c.text, fontSize: 16, paddingVertical: 0, outlineStyle: "none" } as object,
  clear: { width: 40, height: 40, borderRadius: 20, alignItems: "center", justifyContent: "center" },
}));

export function SearchPill({ value, onChange, placeholder }: { value: string; onChange(text: string): void; placeholder: string }) {
  return <View style={searchPillStyles.search}>
    <Search size={18} color={c.muted} />
    <TextInput value={value} onChangeText={onChange} placeholder={placeholder} placeholderTextColor={c.muted}
      accessibilityLabel={placeholder} autoCorrect={false} style={searchPillStyles.searchInput} />
    {!!value && <Pressable accessibilityRole="button" accessibilityLabel="Clear search" onPress={() => onChange("")} hitSlop={8}>
      <X size={16} color={c.muted} />
    </Pressable>}
  </View>;
}

export const searchPillStyles = themed(() => ({
  search: { flexDirection: "row", alignItems: "center", gap: 10, height: 44, borderRadius: 22, paddingHorizontal: 14, backgroundColor: c.elevated, marginBottom: 16 },
  searchInput: { flex: 1, minWidth: 0, color: c.text, fontSize: 15, paddingVertical: 0, outlineStyle: "none" } as object,
}));
