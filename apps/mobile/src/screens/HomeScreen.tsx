import { useEffect, useRef } from "react";
import { Pressable, RefreshControl, ScrollView, StyleSheet, View } from "react-native";
import { Text } from "../ui/text";
import { Heart, Users } from "../ui/icons";
import { f } from "../features/plugins/styles";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { LIKED_COLORS, homeLead, homeMood } from "@mint/client/home";
import { searchesBeyond } from "@mint/client/plugins";
import { importInvite } from "@mint/client/spotify-import";
import { homeStations, stationKind, stationLine } from "@mint/client/stations";
import { Button, HostLogo, TileArt } from "../ui/primitives";
import { colors, styles as themed } from "../ui/theme";
import { CoverCard } from "../ui/cards";
import { skin, word } from "../ui/looks";
import { MintCover } from "../ui/cover";
import { loadStations, useStations } from "../features/stations/store";
import { FeatureCard, FeatureRow, QuickPicks, Shelf, useCardWidth } from "../ui/cards";
import { tileRoute, useTilePlay, shelfRoute } from "../features/discover/tiles";
import { homeSong, type HomeData } from "../features/discover/data";
import { Props } from "../ui/cards";
import { MixCards } from "./MixScreen";
import { WrappedBanner } from "../features/discover/Wrapped";
import { StationShelf } from "./StationScreen";
import { useStage } from "../features/apps/stage";
import { hostFor, useHosted } from "../features/host/session";
import { FeatureBell } from "../features/plugins/bell";
import { FeatureHomeCards } from "../features/plugins/home";
import { useSources } from "../features/sources";
import { usePage } from "../hooks/useRequest";
import { Starters } from "../features/discover/Starters";
import { PlanCard } from "../features/plan/PlanHost";
import { AssistantButton } from "../features/help/assistant";
import { UpdateCard } from "../features/settings/update";
import { Invites, ListeningNow, useLoadPeople } from "../features/social/people";
import { SongShelf } from "../features/discover/SongList";

export function TileShelf({ screen, shelf, playback }: Props & { shelf: Extract<HomeData["shelves"][number], { kind: "cards" | "artists" }>; playback: ReturnType<typeof useTilePlay> }) {
  const all = shelfRoute(shelf.id);
  return <Shelf title={shelf.title} subtitle={shelf.subtitle} onShowAll={all ? () => screen.go(all) : undefined}>
    {shelf.items.map((tile, i) => <CoverCard key={`${tile.kind}:${tile.id}:${i}`} title={tile.title} subtitle={tile.subtitle}
      uri={screen.client.url(tile.imageUrl)} uris={tile.artworkUrls?.map(url => screen.client.url(url)!)} liked={tile.kind === "liked"}
      round={shelf.kind === "artists" || tile.kind === "artist"}
      onPress={() => screen.go(tileRoute(tile))}
      onPlay={playback.playable(tile) ? () => void playback.play(tile) : undefined} pending={playback.pending(tile)} />)}
  </Shelf>;
}

/** Any shelves the server puts together: Home's, or what plugins found. */
export function Shelves({ screen, shelves }: Props & { shelves: HomeData["shelves"] }) {
  const playback = useTilePlay(screen);
  return shelves.filter(shelf => shelf.items.length).map(shelf => shelf.kind === "songs"
    ? <SongShelf key={shelf.id} screen={screen} title={shelf.title} subtitle={shelf.subtitle}
      onShowAll={shelfRoute(shelf.id) ? () => screen.go(shelfRoute(shelf.id)!) : undefined} songs={shelf.items.map(homeSong)} />
    : <TileShelf key={shelf.id} screen={screen} shelf={shelf} playback={playback} />);
}

/** The large cards at the top: whoever hosts the music, the latest listen, Liked Songs and the first chart or station. */
function Features({ screen, lead, playback }: Props & { lead: ReturnType<typeof homeLead<HomeData["quickPicks"][number]>>; playback: ReturnType<typeof useTilePlay> }) {
  const { liked, recent } = lead, stage = useStage(), finding = useRef(false), hosted = useHosted();
  /** One of Mint's own mixes, or the host with a set of songs until there is one. */
  const openHost = async () => {
    const host = hostFor(screen.client);
    if (!host || finding.current) return;
    finding.current = true;
    const mixes = !host.snapshot().active && await stage.dj();
    finding.current = false;
    if (!mixes) { host.open(); screen.go({ kind: "player", id: "host" }); }
  };
  const art = skin() ? colors.mint : "rgba(255,255,255,0.9)";
  const station = homeStations(useStations(screen.client).stations ?? [])[0];
  const play = (tile: HomeData["quickPicks"][number]) => ({ onPress: () => screen.go(tileRoute(tile)), pending: playback.pending(tile),
    onPlay: playback.playable(tile) ? () => void playback.play(tile) : undefined });
  return <FeatureRow>
    {hosted?.card && <FeatureCard {...hosted.card} colors={hosted.colors}
      art={<HostLogo size={150} color={art} />} onPress={() => void openHost()} />}
    {recent && <FeatureCard kicker="Recently played" title={recent.title} text={recent.subtitle} uri={screen.client.url(recent.imageUrl)}
      art={<TileArt uri={screen.client.url(recent.imageUrl)} uris={recent.artworkUrls?.map(url => screen.client.url(url)!)} size={136} radius={12} />} {...play(recent)} />}
    {liked && <FeatureCard kicker="Your favorites" title="Liked Songs" text={liked.subtitle} colors={LIKED_COLORS}
      art={<Heart size={140} color={art} fill={art} />} {...play(liked)} />}
    <FeatureHomeCards screen={screen} />
    {station && <FeatureCard kicker={stationKind(station)} title={station.title} text={stationLine(station)} colors={[station.cover.accent, station.cover.paper]}
      art={<MintCover cover={station.cover} size={136} radius={12} />} onPress={() => screen.go({ kind: "station", id: station.id, title: station.title })} />}
  </FeatureRow>;
}

export function Home({ screen }: Props) {
  const page = usePage<HomeData>(screen.client, "/api/music/home");
  const playback = useTilePlay(screen);
  const loadPeople = useLoadPeople();
  const { top } = useSafeAreaInsets();
  const { greeting } = homeMood(new Date().getHours());
  const data = page.data;
  const stale = page.failed && !!data;
  useEffect(() => { if (stale) screen.notify("Couldn’t refresh Home. Try again."); }, [stale, screen.notify]);
  const beyond = searchesBeyond(useSources()), empty = !data?.quickPicks.length && !data?.shelves.length;
  const lead = homeLead(data?.quickPicks ?? []);
  return <ScrollView contentContainerStyle={[h.page, { paddingTop: top + 20 }]} refreshControl={<RefreshControl tintColor={colors.mint}
    progressViewOffset={top} refreshing={!!page.refreshing} onRefresh={() => { page.retry(); void loadStations(screen.client); void loadPeople?.(); }} />}>
    <View style={h.head}><Text accessibilityRole="header" numberOfLines={1} adjustsFontSizeToFit minimumFontScale={0.6} style={[h.greeting, { flex: 1 }, skin()?.greeting]}>{word("greeting", greeting)}</Text><PeopleButton screen={screen} /><FeatureBell screen={screen} /><AssistantButton /></View>
    <Invites screen={screen} />
    <ListeningNow screen={screen} />
    <PlanCard go={screen.go} client={screen.client} />
    <UpdateCard client={screen.client} offline={screen.offline} notify={screen.notify} />
    {page.failed && !data ? <View style={{ paddingVertical: 40, gap: 16, alignItems: "flex-start" }}>
      <Text style={{ color: colors.danger, fontSize: 15 }}>Home couldn’t load.</Text>
      <Button label="Try again" onPress={page.retry} />
    </View> : !data ? <HomeSkeleton /> : <>
      <WrappedBanner screen={screen} />
      {!empty || beyond ? <Features screen={screen} lead={lead} playback={playback} /> : <FeatureHomeCards screen={screen} alone />}
      <QuickPicks tiles={lead.picks} screen={screen} />
      <MixCards screen={screen} mixes={data.mixes} />
      {empty && <Starters screen={screen} reload={page.retry}><BringMusic screen={screen} /></Starters>}
      {/* Your own music first, then stations, then the rest. */}
      <Shelves screen={screen} shelves={data.shelves.slice(0, 2)} />
      <StationShelf screen={screen} />
      <Shelves screen={screen} shelves={data.shelves.slice(2)} />
    </>}
  </ScrollView>;
}

/** Everybody here, one tap from Home. */
function PeopleButton({ screen }: Props) {
  return screen.offline ? null : <Pressable accessibilityRole="button" accessibilityLabel="People" hitSlop={6} onPress={() => screen.go({ kind: "people", title: "People" })} style={({ pressed }) => [f.bell, pressed && { opacity: 0.7 }]}><Users size={21} color={colors.strong} /></Pressable>;
}

function BringMusic({ screen }: Props) {
  const { imports } = useSources();
  const { data } = usePage<Parameters<typeof importInvite>[0]>(screen.client, imports ? "/api/spotify-import" : "");
  const label = imports && importInvite(data);
  return label ? <Button label={label} onPress={() => screen.go({ kind: "imports" })} /> : null;
}

export function HomeSkeleton() {
  const width = useCardWidth();
  return <View accessibilityLabel="Loading your music">
    <View style={{ flexDirection: "row", gap: 12, marginRight: -20, overflow: "hidden" }}>
      {[0, 1].map(i => <View key={i} style={h.skeletonFeature} />)}
    </View>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10, marginTop: 20 }}>
      {Array.from({ length: 6 }, (_, i) => <View key={i} style={h.skeletonTile} />)}
    </View>
    <View style={{ marginTop: 40, height: 24, width: 192, borderRadius: 4, backgroundColor: colors.elevated }} />
    <View style={{ flexDirection: "row", marginTop: 16, marginHorizontal: -8 }}>
      {[0, 1, 2].map(i => <View key={i} style={{ width, padding: 8 }}>
        <View style={{ width: width - 16, height: width - 16, borderRadius: 8, backgroundColor: colors.elevated }} />
      </View>)}
    </View>
  </View>;
}

export const h = themed(() => ({
  page: { paddingHorizontal: 20, paddingBottom: 32 },
  head: { flexDirection: "row", alignItems: "flex-start", gap: 12 },
  greeting: { color: colors.text, fontSize: 34, fontWeight: "800", letterSpacing: -1, paddingBottom: 18 },
  cardTitle: { color: colors.text, fontSize: 14, fontWeight: "600", marginTop: 8 },
  cardSubtitle: { color: colors.muted, fontSize: 12, marginTop: 2 },
  skeletonTile: { flexBasis: "45%", flexGrow: 1, height: 60, borderRadius: 14, backgroundColor: "rgba(37,43,46,0.6)" },
  skeletonFeature: { width: 300, height: 184, borderRadius: 24, backgroundColor: "rgba(37,43,46,0.6)" },
}));
