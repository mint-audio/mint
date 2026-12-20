import React, { type ReactNode } from "react";
import { Platform, Pressable, StyleSheet, View, ActivityIndicator, ScrollView } from "react-native";
import { Text } from "./text";
import { Image } from "expo-image";
import MaskedView from "@react-native-masked-view/masked-view";
import { LinearGradient } from "expo-linear-gradient";
import { ArrowDownCircle, MoreHorizontal, Play, Shuffle } from "./icons";
import { AlsoMark, Art, TileArt, Button } from "./primitives";
import type { Also } from "@mint/client/plugin-links";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useRoom } from "../hooks/useRoom";
import { usePageTitle } from "./pageHeader";
import { colors as c, s, colors, styles as themed } from "./theme";
import type { Cover } from "@mint/client/stations";
import { MintCover } from "./cover";
import { Resource } from "../hooks/useRequest";

/** The top of every album, playlist, station and Liked Songs: cover, title, who made it, how much there is, then Play. */
export function CollectionHeader({ uri, uris, liked, cover, title, byline, onByline, meta, also, description, disabled, loading, onPlay, onShuffle, children }: {
  uri?: string; /** A playlist's cover. */ uris?: string[]; liked?: boolean; /** Generated art, for stations. */ cover?: Cover; title: string; byline?: ReactNode; onByline?: () => void;
  meta?: string; /** Other sources that have it. */ also?: readonly Also[]; description?: string | null; disabled?: boolean; /** Play was pressed and is waiting for songs. */ loading?: boolean; onPlay(): void; onShuffle(): void; /** More round actions. */ children?: ReactNode;
}) {
  const { width, wide } = useRoom();
  const size = Math.min(width - 136, wide ? 232 : 256), { top } = useSafeAreaInsets(), titled = usePageTitle(title);
  const art = <View style={[headerStyles.art, wide && { alignSelf: "auto", marginBottom: 0 }]}>{cover ? <MintCover cover={cover} size={size} /> : <TileArt uri={uri} uris={uris} liked={liked} size={size} radius={8} />}</View>;
  const words = <>
    <Text accessibilityRole="header" onLayout={wide ? undefined : titled} style={[headerStyles.title, wide && headerStyles.large]} numberOfLines={3}>{title}</Text>
    {!!byline && <Text style={headerStyles.byline} onPress={onByline}>{byline}</Text>}
    {!!meta && <Text style={headerStyles.meta}>{meta}</Text>}
    {!!also?.length && <View style={{ flexDirection: "row", marginTop: 8 }}><AlsoMark also={also} /></View>}
    {!!description && <Text style={[headerStyles.meta, { marginTop: 8, lineHeight: 20 }]}>{description}</Text>}
  </>;
  // Side by side in a wide window, one below the other on a phone.
  return <View style={[headerStyles.header, { paddingTop: top + (wide ? 64 : 12) }]}>
    {wide ? <View onLayout={titled} style={headerStyles.beside}>{art}<View style={{ flex: 1, minWidth: 0 }}>{words}</View></View> : <>{art}{words}</>}
    <View style={headerStyles.actions}>
      <Pressable accessibilityRole="button" accessibilityLabel="Play" accessibilityState={{ disabled: disabled || loading, busy: loading }} disabled={disabled || loading} onPress={onPlay}
        style={({ pressed }) => [headerStyles.play, pressed && { transform: [{ scale: 0.96 }], backgroundColor: c.mintStrong }, disabled && { opacity: 0.4 }]}>
        {loading ? <ActivityIndicator color={c.ink} /> : <Play size={24} color={c.ink} fill={c.ink} style={{ marginLeft: 3 }} />}
      </Pressable>
      <ActionIcon label="Shuffle" onPress={onShuffle} disabled={disabled || loading}><Shuffle size={24} color={c.muted} /></ActionIcon>
      {children}
    </View>
  </View>;
}

/** Fades its content out at the bottom, so whatever is behind shows through. */
function FadeOut({ children, style }: { children: ReactNode; style: object }) {
  if (Platform.OS === "web") {
    const mask = "linear-gradient(#000 55%, transparent)";
    return <View style={[style, { maskImage: mask, WebkitMaskImage: mask } as object]}>{children}</View>;
  }
  return <MaskedView style={style} maskElement={<LinearGradient colors={["#000", "#000", "transparent"]} locations={[0, 0.55, 1]} style={{ flex: 1 }} />}>{children}</MaskedView>;
}

/**
 * Artist hero, as Apple Music: the photo runs edge to edge under the status bar and fades into a
 * wash of its own colours; the name sits on the photo with a big play button on the right.
 */
export function ArtistHero({ uri, title, onPlay, disabled, children }: {
  uri?: string; title: string; onPlay(): void; disabled?: boolean; children?: ReactNode;
}) {
  const { width, wide } = useRoom();
  const height = wide ? 400 : Math.min(width * 1.05, 520), titled = usePageTitle(title);
  return <View>
    <View style={{ height, overflow: "hidden" }}>
      <FadeOut style={StyleSheet.absoluteFill}>
        {uri ? <Image source={uri} contentFit="cover" pointerEvents="none" transition={250} style={StyleSheet.absoluteFill} />
          : <LinearGradient colors={["#3fe0a0", "#0b58b8"]} style={StyleSheet.absoluteFill} />}
        <LinearGradient pointerEvents="none" colors={["rgba(0,0,0,0.35)", "rgba(0,0,0,0)"]} style={{ height: 120 }} />
      </FadeOut>
      <View onLayout={titled} style={artistStyles.nameRow}>
        <Text accessibilityRole="header" style={[artistStyles.name, wide && { fontSize: 76, lineHeight: 84, letterSpacing: -2.4 }]} numberOfLines={2} adjustsFontSizeToFit minimumFontScale={0.6}>{title}</Text>
        <Pressable accessibilityRole="button" accessibilityLabel="Play" disabled={disabled} onPress={onPlay}
          style={({ pressed }) => [artistStyles.play, pressed && { transform: [{ scale: 0.94 }] }, disabled && { opacity: 0.5 }]}>
          <Play size={26} color={c.ink} fill={c.ink} style={{ marginLeft: 3 }} />
        </Pressable>
      </View>
    </View>
    {!!children && <View style={artistStyles.pills}>{children}</View>}
  </View>;
}

/** Glassy pill with an icon and a short label: shuffle, radio, follow. */
export function Pill({ label, icon, onPress, active, disabled }: {
  label: string; icon: ReactNode; onPress(): void; active?: boolean; disabled?: boolean;
}) {
  return <Pressable accessibilityRole="button" accessibilityState={{ selected: active, disabled }} disabled={disabled} onPress={onPress}
    style={({ pressed }) => [artistStyles.pill, active && artistStyles.pillActive, pressed && { transform: [{ scale: 0.96 }], opacity: 0.85 }, disabled && { opacity: 0.45 }]}>
    {icon}<Text style={[artistStyles.pillText, active && { color: c.ink }]}>{label}</Text>
  </Pressable>;
}

/** One highlighted release: artwork, a coloured kicker, title and a detail line. */
export function Feature({ uri, kicker, title, detail, onPress }: {
  uri?: string; kicker: string; title: string; detail?: string; onPress(): void;
}) {
  return <Pressable accessibilityRole="button" accessibilityLabel={`${kicker}: ${title}`} onPress={onPress}
    style={({ pressed }) => [artistStyles.feature, pressed && { opacity: 0.75 }]}>
    {!!uri && <Image source={uri} blurRadius={50} contentFit="cover" pointerEvents="none" style={[StyleSheet.absoluteFill, { opacity: 0.45 }]} />}
    <Art uri={uri} size={104} radius={8} />
    <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
      <Text style={artistStyles.kicker}>{kicker}</Text>
      <Text style={artistStyles.featureTitle} numberOfLines={2}>{title}</Text>
      {!!detail && <Text style={artistStyles.featureDetail} numberOfLines={1}>{detail}</Text>}
    </View>
  </Pressable>;
}

const artistStyles = themed(() => ({
  nameRow: { position: "absolute", left: 20, right: 20, bottom: 8, flexDirection: "row", alignItems: "flex-end", gap: 16 },
  name: { flex: 1, color: "#fff", fontSize: 44, lineHeight: 48, fontWeight: "900", letterSpacing: -1.2,
    textShadowColor: "rgba(0,0,0,0.35)", textShadowRadius: 18, textShadowOffset: { width: 0, height: 2 } },
  play: { width: 60, height: 60, borderRadius: 30, backgroundColor: c.mint, alignItems: "center", justifyContent: "center",
    shadowColor: "#000", shadowOpacity: 0.45, shadowRadius: 18, shadowOffset: { width: 0, height: 8 } },
  pills: { flexDirection: "row", flexWrap: "wrap", gap: 8, paddingHorizontal: 20, paddingTop: 14, paddingBottom: 4 },
  pill: { flexDirection: "row", alignItems: "center", gap: 6, height: 36, paddingHorizontal: 14, borderRadius: 18,
    backgroundColor: "rgba(255,255,255,0.14)", borderWidth: StyleSheet.hairlineWidth, borderColor: "rgba(255,255,255,0.18)" },
  pillActive: { backgroundColor: "#f2f5f4", borderColor: "#f2f5f4" },
  pillText: { color: "#fff", fontSize: 14, fontWeight: "700" },
  feature: { flexDirection: "row", alignItems: "center", gap: 16, marginHorizontal: 16, marginTop: 20, padding: 12,
    borderRadius: 16, overflow: "hidden", backgroundColor: "rgba(255,255,255,0.08)" },
  kicker: { color: c.mint, fontSize: 12, fontWeight: "800", letterSpacing: 0.8, textTransform: "uppercase" },
  featureTitle: { color: c.text, fontSize: 19, lineHeight: 23, fontWeight: "800", letterSpacing: -0.3 },
  featureDetail: { color: c.muted, fontSize: 14 },
}));

export function ActionIcon({ label, onPress, disabled, children }: { label: string; onPress(): void; disabled?: boolean; children: ReactNode }) {
  return <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={disabled} onPress={onPress}
    style={({ pressed }) => [headerStyles.icon, pressed && { backgroundColor: c.hover }, disabled && { opacity: 0.4 }]}>{children}</Pressable>;
}

export const DownloadGlyph = ({ done }: { done?: boolean }) => <ArrowDownCircle size={24} color={done ? c.mint : c.muted} />;

export const MoreGlyph = () => <MoreHorizontal size={24} color={c.muted} />;

export const headerStyles = themed(() => ({
  header: { paddingTop: 16, paddingBottom: 12 },
  art: { alignSelf: "center", marginBottom: 24, borderRadius: 8, shadowColor: "#000", shadowOpacity: 0.5, shadowRadius: 30, shadowOffset: { width: 0, height: 20 } },
  title: { color: c.text, fontSize: 32, lineHeight: 36, fontWeight: "800", letterSpacing: -0.6 },
  large: { fontSize: 56, lineHeight: 62, letterSpacing: -1.6 },
  beside: { flexDirection: "row", alignItems: "flex-end", gap: 28 },
  byline: { color: c.text, fontSize: 14, fontWeight: "700", marginTop: 12 },
  meta: { color: "rgba(255,255,255,0.72)", fontSize: 14, marginTop: 4 },
  actions: { flexDirection: "row", alignItems: "center", gap: 4, marginTop: 20 },
  play: { width: 56, height: 56, borderRadius: 28, backgroundColor: c.mint, alignItems: "center", justifyContent: "center",
    shadowColor: "#000", shadowOpacity: 0.38, shadowRadius: 28, shadowOffset: { width: 0, height: 20 } },
  icon: { width: 48, height: 48, borderRadius: 24, alignItems: "center", justifyContent: "center" },
}));

export function Loading({ page, label }: { page: Resource<unknown>; label: string }) {
  if (page.data) return null;
  return page.failed ? <View style={s.actions}>
    <Text style={s.muted}>{label} couldn’t load.</Text><Button label="Try again" onPress={page.retry} />
  </View> : <ActivityIndicator style={s.space} color={colors.mint} accessibilityLabel={`Loading ${label}`} />;
}

export function Heading({ title, subtitle }: { title: string; subtitle?: string | null }) {
  return <View style={s.space}><Text style={s.heading}>{title}</Text>
    {!!subtitle && <Text style={s.muted}>{subtitle}</Text>}</View>;
}

export function Tabs({ labels, active, select }: { labels: string[]; active: number; select(index: number): void }) {
  return <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={s.chips}
    keyboardShouldPersistTaps="handled">
    {labels.map((label, i) => <Pressable key={label} accessibilityRole="button" accessibilityState={{ selected: active === i }}
      onPress={() => select(i)} style={[s.chip, active === i && { backgroundColor: colors.mint }]}>
      <Text style={[s.label, active === i && { color: colors.ink }]}>{label}</Text>
    </Pressable>)}
  </ScrollView>;
}
