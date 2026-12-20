import React, { Children, useRef, useState, type ReactNode } from "react";
import { Pressable, StyleSheet, View, FlatList, ScrollView } from "react-native";
import { Text } from "./text";
import { colors as c, s, styles as themed, worn } from "./theme";
import { AlsoMark, TileArt, PlayFab } from "./primitives";
import type { ScreenProps } from "../types";
import type { Tile } from "../features/discover/data";
import { tileRoute } from "../features/discover/tiles";
import { Heading } from "./headers";
import { ChevronLeft, ChevronRight } from "./icons";
import { over, useColumns, useRoom } from "../hooks/useRoom";
import { Image } from "expo-image";
import { tileColors, type Station } from "@mint/client/stations";
import { MintCover } from "./cover";
import { skin, Sleeve } from "./looks";
import { LinearGradient } from "expo-linear-gradient";

/** Square or round cover card: art with a play button, then title and subtitle. */
export function CoverCard({ title, subtitle, uri, uris, liked, round, onPress, onPlay, pending, art: drawn, badge, width: wanted, faded }: {
  title: string; subtitle?: string | null; uri?: string; uris?: string[]; liked?: boolean; round?: boolean;
  /** Without it the card only shows something. */ onPress?: () => void; onPlay?: () => void; pending?: boolean;
  /** Drawn in place of a picture. */ art?: (size: number) => ReactNode; /** A word on the picture. */ badge?: string; /** In a grid. */ width?: number; /** It needs a connection. */ faded?: boolean;
}) {
  const usual = useCardWidth(), width = wanted ?? usual;
  const art = width - 16, { cards } = worn().layout;
  // Themes that only use text list the names, with nothing to look at.
  if (cards === "line") return <Pressable accessibilityRole="button" accessibilityLabel={title} disabled={!onPress} onPress={onPress} style={({ pressed }) => [coverCardStyles.card, faded && { opacity: 0.45 }, { width: wanted ?? width * 1.3 }, pressed && { backgroundColor: c.hover }]}>
    <Text numberOfLines={1} style={coverCardStyles.cardTitle}>{`> ${title}`}</Text>
    <Text numberOfLines={1} style={coverCardStyles.cardSubtitle}>{`  ${subtitle || (round ? "Artist" : "")}`}</Text>
  </Pressable>;
  const middle = cards === "icon" && { textAlign: "center" as const };
  // The play button is a sibling over the card, not inside it: nested buttons are invalid on web and
  // would make screen readers announce one merged control.
  return <View style={[{ width }, faded && { opacity: 0.45 }]}>
    <Pressable accessibilityRole="button" accessibilityLabel={badge ? `${title}, ${badge}` : title} disabled={!onPress} onPress={onPress}
      style={state => [coverCardStyles.card, (state.pressed || over(state)) && { backgroundColor: c.hover }]}>
      <View style={[coverCardStyles.shadow, round && { borderRadius: art / 2 }]}><Sleeve size={art} round={round}>{size => drawn?.(size) ?? <TileArt uri={uri} uris={uris} size={size} liked={liked} round={round} radius={12} />}</Sleeve>{!!badge && <Text numberOfLines={1} style={coverCardStyles.badge}>{badge}</Text>}</View>
      <Text numberOfLines={1} style={[coverCardStyles.cardTitle, middle]}>{title}</Text>
      <Text numberOfLines={1} style={[coverCardStyles.cardSubtitle, middle]}>{subtitle || (round ? "Artist" : " ")}</Text>
    </Pressable>
    {onPlay && <PlayFab label={title} onPress={onPlay} pending={pending} style={[coverCardStyles.cardFab, { top: 8 + art - 56 }]} />}
  </View>;
}

export const coverCardStyles = themed(() => ({
  card: { padding: 8, borderRadius: 8 },
  shadow: { borderRadius: 8, shadowColor: "#000", shadowOpacity: 0.38, shadowRadius: 28, shadowOffset: { width: 0, height: 20 } },
  cardFab: { position: "absolute", right: 16 },
  badge: { position: "absolute", left: 8, top: 8, maxWidth: "80%", color: c.text, fontSize: 11, fontWeight: "800", backgroundColor: c.surface, borderRadius: 10, overflow: "hidden", paddingHorizontal: 8, paddingVertical: 3 },
  cardTitle: { color: c.text, fontSize: 14, fontWeight: "600", marginTop: 8 },
  cardSubtitle: { color: c.muted, fontSize: 12, marginTop: 2 },
}));

/** Card width on the web phone layout: min(42vw, 11.5rem) plus the tile's 8 pt padding. */
export function useCardWidth() {
  return Math.min(useRoom().width * 0.42, 184);
}

/** A mouse can't swipe: buttons that move a rail by most of what it shows. */
function useArrows(width: number, go: (offset: number) => void) {
  const at = useRef(0), [ends, setEnds] = useState({ start: true, end: false });
  const move = (way: number) => go(Math.max(0, at.current + way * width * 0.8));
  const follow = { scrollEventThrottle: 60, onScroll: ({ nativeEvent: { contentOffset, contentSize, layoutMeasurement } }: { nativeEvent: { contentOffset: { x: number }; contentSize: { width: number }; layoutMeasurement: { width: number } } }) => {
    at.current = contentOffset.x;
    const next = { start: contentOffset.x < 8, end: contentOffset.x + layoutMeasurement.width > contentSize.width - 8 };
    setEnds(old => old.start === next.start && old.end === next.end ? old : next);
  } };
  const arrows = <View style={{ flexDirection: "row" }}>{([[-1, "Scroll back", ChevronLeft, ends.start], [1, "Scroll on", ChevronRight, ends.end]] as const).map(([way, label, Icon, off]) =>
    <Pressable key={way} accessibilityRole="button" accessibilityLabel={label} disabled={off} onPress={() => move(way)} style={state => [shelfStyles.arrow, (state.pressed || over(state)) && { backgroundColor: c.hover }, off && { opacity: 0.35 }]}>
      <Icon size={20} color={c.text} /></Pressable>)}</View>;
  return { follow, arrows };
}

/** A titled horizontal shelf with an optional kicker and "Show all". */
export function Shelf({ title, subtitle, onShowAll, rows, children }: {
  /** Without it there are only the cards. */ title?: string; subtitle?: string | null; onShowAll?: () => void; rows?: boolean; children: ReactNode;
}) {
  const list = useRef<FlatList>(null), { wide, width } = useRoom(), rail = useArrows(width, offset => list.current?.scrollToOffset({ offset }));
  return <View style={shelfStyles.shelf}>
    {!!title && <View style={shelfStyles.shelfHeader}>
      <View style={shelfStyles.grow}>
        {!!subtitle && <Text numberOfLines={1} style={shelfStyles.kicker}>{subtitle}</Text>}
        <Text accessibilityRole="header" numberOfLines={1} style={[shelfStyles.shelfTitle, skin()?.section]} onPress={onShowAll}>{title}</Text>
      </View>
      {onShowAll && <Pressable accessibilityRole="button" accessibilityLabel={`Show all: ${title}`} onPress={onShowAll} style={shelfStyles.showAll}>
        <Text style={shelfStyles.showAllText}>Show all</Text>
      </Pressable>}
      {wide && rail.arrows}
    </View>}
    {/* Only the cards near the screen exist, so a long Home stays light. */}
    <FlatList ref={list} {...rail.follow} horizontal data={Children.toArray(children)} keyExtractor={(item, i) => (item as { key?: string }).key ?? String(i)} renderItem={({ item }) => <>{item}</>}
      initialNumToRender={wide ? Math.ceil(width / (rows ? 384 : 184)) + 1 : rows ? 2 : 3} maxToRenderPerBatch={wide ? 8 : 3} windowSize={3} showsHorizontalScrollIndicator={false} decelerationRate="fast" keyboardShouldPersistTaps="handled"
      style={shelfStyles.bleed} contentContainerStyle={rows ? shelfStyles.rowsRail : shelfStyles.rail} />
  </View>;
}

/** A large colourful card that leads Home: what it is, why, and one tap to play. */
export function FeatureCard({ kicker, title, text, colors, uri, art, onPress, onPlay, pending, alone }: {
  kicker: string; title: string; text?: string | null; colors?: readonly [string, string]; /** Tints the card when there are no colours. */ uri?: string;
  art: ReactNode; onPress(): void; onPlay?: () => void; pending?: boolean; /** The only one, over the whole width. */ alone?: boolean;
}) {
  const { width } = useRoom(), { features } = worn().layout, look = skin();
  if (features === "menu") return <Pressable accessibilityRole="button" accessibilityLabel={`${title}. ${text ?? kicker}`} onPress={onPress}
    style={({ pressed }) => [featureStyles.entry, look?.face, pressed && { opacity: 0.7 }]}><Text numberOfLines={1} style={[featureStyles.entryText, look?.faceText]}>{title}</Text></Pressable>;
  const calm = features === "plain", ink = look?.faceText.color ?? c.text;
  return <View style={alone ? undefined : { width: Math.min(width - 72, 340) }}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${title}. ${text ?? kicker}`} onPress={onPress}
      style={({ pressed }) => [featureStyles.card, calm && look?.face, pressed && { transform: [{ scale: 0.98 }] }]}>
      {calm ? null : colors ? <LinearGradient colors={colors} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={StyleSheet.absoluteFill} />
        : <><Image source={uri} blurRadius={50} contentFit="cover" style={StyleSheet.absoluteFill} /><View style={[StyleSheet.absoluteFill, { backgroundColor: "rgba(17,19,20,0.45)" }]} /></>}
      <View pointerEvents="none" style={featureStyles.art}>{art}</View>
      <Text style={[featureStyles.kicker, calm && { color: c.mint }]}>{kicker}</Text>
      <Text numberOfLines={2} style={[featureStyles.title, alone && { maxWidth: "62%" }, calm && { color: ink }]}>{title}</Text>
      <View style={{ flex: 1 }} />
      {!!text && <Text numberOfLines={2} style={[featureStyles.text, calm && { color: c.muted }]}>{text}</Text>}
    </Pressable>
    {onPlay && <PlayFab label={title} onPress={onPlay} pending={pending} style={featureStyles.play} />}
  </View>;
}

export const featureStyles = themed(() => ({
  rail: { gap: 12, paddingHorizontal: 20 },
  entry: { minHeight: 50, alignItems: "center", justifyContent: "center", paddingHorizontal: 14, backgroundColor: c.elevated },
  entryText: { color: c.text, fontSize: 16, fontWeight: "700" },
  card: { height: 184, borderRadius: 24, overflow: "hidden", padding: 20, backgroundColor: c.elevated },
  art: { position: "absolute", right: -22, bottom: -26, transform: [{ rotate: "12deg" }] },
  kicker: { color: "rgba(255,255,255,0.85)", fontSize: 13, fontWeight: "700" },
  title: { color: "#ffffff", fontSize: 27, lineHeight: 31, fontWeight: "800", letterSpacing: -0.7, marginTop: 4, maxWidth: "88%" },
  text: { color: "rgba(255,255,255,0.9)", fontSize: 14, lineHeight: 19, fontWeight: "500", maxWidth: "54%" },
  play: { position: "absolute", right: 16, bottom: 16 },
}));

/** The large cards side by side, or one below the other where the theme makes them a menu. */
export function FeatureRow({ children }: { children: ReactNode }) {
  if (worn().layout.features === "menu") return <View style={{ gap: 10 }}>{children}</View>;
  return <ScrollView horizontal showsHorizontalScrollIndicator={false} decelerationRate="fast" style={shelfStyles.bleed} contentContainerStyle={featureStyles.rail}>{children}</ScrollView>;
}

/** Home's quick-pick tiles, two across on a phone and three on a wide screen: art flush left, bold two-line title. */
export function QuickPicks({ tiles, screen }: { tiles: Tile[]; screen: ScreenProps }) {
  const { wide, width } = useRoom();
  if (!tiles.length) return null;
  return <View style={shelfStyles.quick}>
    {tiles.map(tile => <Pressable key={`${tile.kind}:${tile.id}`} accessibilityRole="button" accessibilityLabel={tile.title}
      onPress={() => screen.go(tileRoute(tile))} style={state => [shelfStyles.quickTile, wide && { flexGrow: 0, flexBasis: "auto", width: (width - 60) / 3 }, skin()?.face, (state.pressed || over(state)) && { backgroundColor: c.hover }]}>
      {/* Each tile is tinted by its own cover. */}
      {!skin() && !!tile.imageUrl && <Image source={screen.client.url(tile.imageUrl)} blurRadius={40} contentFit="cover" style={[StyleSheet.absoluteFill, { opacity: 0.75 }]} />}
      <TileArt uri={screen.client.url(tile.imageUrl)} uris={tile.artworkUrls?.map(url => screen.client.url(url)!)} size={60} liked={tile.kind === "liked"} radius={0} />
      <Text numberOfLines={2} style={[shelfStyles.quickTitle, skin()?.faceText]}>{tile.title}</Text>
    </Pressable>)}
  </View>;
}

/** Song rows in columns of three, as the web's `layout="rows"` shelf. */
export function rowColumns<T>(items: T[]) {
  const columns: T[][] = [];
  for (let i = 0; i < items.length; i += 3) columns.push(items.slice(i, i + 3));
  return columns;
}

export const shelfStyles = themed(() => ({
  grow: { flex: 1, minWidth: 0 },
  shelf: { marginTop: 36 },
  /* Rails run to both screen edges; their content lines up with the page. */
  bleed: { marginHorizontal: -20 },
  shelfHeader: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, marginBottom: 8 },
  kicker: { color: c.muted, fontSize: 12, fontWeight: "600" },
  shelfTitle: { color: c.text, fontSize: 22, fontWeight: "800", letterSpacing: -0.5 },
  arrow: { width: 36, height: 36, borderRadius: 18, alignItems: "center", justifyContent: "center" },
  showAll: { minHeight: 44, paddingHorizontal: 8, justifyContent: "center" },
  showAllText: { color: c.muted, fontSize: 14, fontWeight: "600" },
  rail: { paddingHorizontal: 12 },
  rowsRail: { gap: 16, paddingHorizontal: 20 },
  quick: { flexDirection: "row", flexWrap: "wrap", gap: 10, marginTop: 20 },
  quickTile: { width: "48.8%", flexGrow: 1, flexBasis: "45%", height: 60, flexDirection: "row", alignItems: "center", gap: 12,
    borderRadius: 14, overflow: "hidden", backgroundColor: c.elevated, paddingRight: 12 },
  quickTitle: { flex: 1, color: c.text, fontSize: 14, fontWeight: "700", lineHeight: 17 },
}));

export type Props = { screen: ScreenProps };

export function Cards({ screen, tiles, title, onOpen }: Props & { tiles: Tile[]; title?: string; onOpen?(tile: Tile): void }) {
  if (!tiles.length) return null;
  return <>
    {title && <Heading title={title} />}
    <FlatList horizontal data={tiles} showsHorizontalScrollIndicator={false} contentContainerStyle={s.rail}
      keyboardShouldPersistTaps="handled" keyExtractor={(tile, i) => `${tile.kind}:${tile.id}:${i}`}
      renderItem={({ item }) => <Card screen={screen} tile={item} size={132} onOpen={onOpen} />} />
  </>;
}

function Card({ screen, tile, size, onOpen }: Props & { tile: Tile; size: number; onOpen?(tile: Tile): void }) {
  return <Pressable accessibilityRole="button" style={[s.card, { width: size }]} onPress={() => { onOpen?.(tile); screen.go(tileRoute(tile)); }}>
    <TileArt uri={screen.client.url(tile.imageUrl)} uris={tile.artworkUrls?.map(url => screen.client.url(url)!)} size={size} round={tile.kind === "artist"} radius={6} />
    <Text style={s.label} numberOfLines={2}>{tile.title}</Text>
    {!!tile.subtitle && (tile.also?.length ? <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}><AlsoMark also={tile.also} /><Text style={[s.muted, { flexShrink: 1 }]} numberOfLines={1}>{tile.subtitle}</Text></View>
      : <Text style={s.muted} numberOfLines={1}>{tile.subtitle}</Text>)}
  </Pressable>;
}

/** A page of cards that goes on as it is scrolled. */
export function CardGrid({ screen, tiles, header, footer, onOpen, onEnd }: Props & {
  tiles: Tile[]; header?: ReactNode; footer?: ReactNode; onOpen?(tile: Tile): void; onEnd?(): void;
}) {
  const { width } = useRoom();
  const columns = Math.max(2, Math.floor(width / 190)), size = (width - 32 - 12 * (columns - 1)) / columns;
  return <FlatList key={columns} numColumns={columns} data={tiles} keyExtractor={(tile, i) => `${tile.kind}:${tile.id}:${i}`} keyboardShouldPersistTaps="handled"
    columnWrapperStyle={{ paddingHorizontal: 16, gap: 12, marginTop: 16 }} contentContainerStyle={s.list} onEndReached={onEnd} onEndReachedThreshold={1.5}
    ListHeaderComponent={<>{header}</>} ListFooterComponent={<>{footer}</>}
    renderItem={({ item }) => <Card screen={screen} tile={item} size={size} onOpen={onOpen} />} />;
}

export function useTileWidth() {
  return useColumns(210).size;
}

/** A bright tile in the station's own colours, with a little album from inside it. */
export function BrowseTile({ station: { title, cover, artworkUrl }, onPress }: { station: Station; onPress(): void }) {
  const width = useTileWidth(), size = width * 0.42;
  return <Pressable accessibilityRole="button" accessibilityLabel={title} onPress={onPress}
    style={({ pressed }) => [browseAllStyles.tile, { width, height: width * (skin() ? 0.42 : 0.78) }, skin()?.face, pressed && { opacity: 0.85, transform: [{ scale: 0.98 }] }]}>
    {!skin() && <LinearGradient colors={tileColors(cover)} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={StyleSheet.absoluteFill} />}
    {!skin() && <View style={[browseAllStyles.cover, { width: size, height: size }]}>
      {artworkUrl ? <Image source={artworkUrl} contentFit="cover" transition={200} style={{ width: size, height: size, borderRadius: 6 }} /> : <MintCover cover={{ ...cover, title: "", caption: "" }} size={size} radius={6} />}
    </View>}
    <Text numberOfLines={2} adjustsFontSizeToFit minimumFontScale={0.8} style={[browseAllStyles.tileLabel, skin()?.faceText]}>{title}</Text>
  </Pressable>;
}

export const browseAllStyles = themed(() => ({
  landing: { paddingHorizontal: 20, paddingTop: 12, paddingBottom: 32 },
  heading: { color: c.text, fontSize: 20, fontWeight: "700" },
  recent: { marginBottom: 32 },
  recentHead: { flexDirection: "row", alignItems: "center", gap: 8, marginBottom: 8 },
  clearAll: { minHeight: 36, paddingHorizontal: 12, borderRadius: 18, justifyContent: "center" },
  clearAllText: { color: c.muted, fontSize: 14, fontWeight: "600" },
  recentRow: { flexDirection: "row", alignItems: "center", gap: 12, padding: 8, marginHorizontal: -8, borderRadius: 8 },
  recentIcon: { width: 48, height: 48, borderRadius: 6, backgroundColor: c.elevated, alignItems: "center", justifyContent: "center" },
  remove: { width: 40, height: 44, marginRight: -8, alignItems: "center", justifyContent: "center" },
  suggestions: { gap: 8, paddingHorizontal: 16, paddingBottom: 8 },
  spelling: { minHeight: 44, flexDirection: "row", alignItems: "center", paddingHorizontal: 16 },
  recentText: { flex: 1, color: c.text, fontSize: 16, fontWeight: "600" },
  grid: { flexDirection: "row", flexWrap: "wrap", gap: 12 },
  tile: { overflow: "hidden", borderRadius: 18, padding: 14,
    shadowColor: "#000", shadowOpacity: 0.28, shadowRadius: 16, shadowOffset: { width: 0, height: 8 } },
  tileLabel: { color: "#ffffff", fontSize: 18, lineHeight: 22, fontWeight: "800", letterSpacing: -0.3 },
  cover: { position: "absolute", right: -10, bottom: -10, borderRadius: 6, transform: [{ rotate: "25deg" }],
    shadowColor: "#000", shadowOpacity: 0.45, shadowRadius: 18, shadowOffset: { width: 0, height: 6 } },
}));
