// Stations, mixtapes and charts. One page for all of them, laid out exactly like a playlist.
import React, { useEffect, useMemo, useState, type ReactNode } from "react";
import { Pressable, ScrollView, StyleSheet, View } from "react-native";
import { Text } from "../ui/text";
import { plural } from "@mint/client/library";
import { homeStations, stationKind, stationLine, stationPath, stationShelves, type Station, type StationDetail } from "@mint/client/stations";
import { Songs } from "../features/discover/SongList";
import { stationOpened, stationSong, toggleStation, useStations } from "../features/stations/store";
import { s } from "../features/library/styles";
import { BrowseTile, browseAllStyles, Shelf, shelfStyles, useCardWidth, type Props } from "../ui/cards";
import { HEADER, usePageScroll, usePageTitle } from "../ui/pageHeader";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { MintCover } from "../ui/cover";
import { CollectionHeader, headerStyles, Loading } from "../ui/headers";
import { LikeButton } from "../ui/likeButton";
import { useWash } from "../ui/wash";
import { SearchPill } from "../ui/primitives";
import { colors as c, styles as themed } from "../ui/theme";

export function StationCard({ station, screen, width }: Props & { station: Station; width: number }) {
  return <Pressable accessibilityRole="button" accessibilityLabel={`${station.title}, ${stationKind(station)}`}
    onPress={() => screen.go({ kind: "station", id: station.id, title: station.title })}
    style={({ pressed }) => [{ width, padding: 8, borderRadius: 12 }, pressed && { backgroundColor: c.hover }]}>
    <MintCover cover={station.cover} size={width - 16} radius={10} />
    <Text numberOfLines={1} style={st.name}>{station.title}</Text>
    <Text numberOfLines={1} style={st.line}>{stationLine(station)}</Text>
  </Pressable>;
}

/** One shelf of stations for Home; the rest are in Search. */
export function StationShelf({ screen }: Props) {
  const width = useCardWidth();
  const { stations } = useStations(screen.client);
  if (!stations?.length) return null;
  return <Shelf title="Stations" onShowAll={() => screen.go({ kind: "stations" })}>
    {homeStations(stations).map(station => <StationCard key={station.id} station={station} screen={screen} width={width} />)}
  </Shelf>;
}

/** Everything to browse, charts included: one grid of tiles for each group. */
export function StationGroups({ screen, empty = null }: Props & { /** Instead of nothing. */ empty?: ReactNode }) {
  const { stations, failed, retry } = useStations(screen.client);
  if (!stations) return <Loading page={{ failed, retry }} label="Stations" />;
  if (!stations.length) return empty;
  return <>{stationShelves(stations).map((shelf, i) => <View key={shelf.title} style={{ marginTop: i ? 36 : 0 }}>
    <Text accessibilityRole="header" style={[shelfStyles.shelfTitle, { marginBottom: 14 }]}>{shelf.title}</Text>
    <View style={browseAllStyles.grid}>{shelf.stations.map(station => <BrowseTile key={station.id} station={station}
      onPress={() => screen.go({ kind: "station", id: station.id, title: station.title })} />)}</View>
  </View>)}</>;
}

export function Stations({ screen }: Props) {
  const { top } = useSafeAreaInsets(), titled = usePageTitle("Stations"), scroll = usePageScroll();
  return <ScrollView {...scroll} contentContainerStyle={[browseAllStyles.landing, { paddingTop: top + HEADER }]}>
    <Text accessibilityRole="header" onLayout={titled} style={[st.heading, { paddingHorizontal: 0, marginHorizontal: 0, marginBottom: 24 }]}>Stations</Text>
    <StationGroups screen={screen} empty={<Text style={{ color: c.muted, fontSize: 15 }}>There are no stations yet.</Text>} />
  </ScrollView>;
}

const plain = (text: string) => text.toLowerCase().normalize("NFKD").replace(/\p{M}/gu, "");
const length = (seconds: number) => seconds >= 3600 ? `${Math.floor(seconds / 3600)} hr ${Math.round(seconds % 3600 / 60)} min` : `${Math.round(seconds / 60)} min`;

export function StationPage({ screen }: Props) {
  const { client, notify, offline } = screen;
  const id = screen.route.id ?? "";
  const path = stationPath(id);
  const { stations } = useStations(client);
  const [station, setStation] = useState(() => client.read<StationDetail>(`get:${path}`));
  const [failed, setFailed] = useState(false);
  const [attempt, retry] = useState(0);
  const [query, setQuery] = useState("");
  const waiting = station?.waiting ?? 0;
  useEffect(() => stationOpened(client, id), [client, id]);
  useEffect(() => {
    let active = true;
    const load = () => client.request<StationDetail>(path).then(next => { if (active) { setStation(next); setFailed(false); } }, () => { if (active) setFailed(true); });
    void load();
    // Songs still being looked up arrive a few at a time.
    const timer = waiting ? setInterval(load, 5000) : undefined;
    return () => { active = false; clearInterval(timer); };
  }, [client, path, attempt, !waiting]);
  const all = useMemo(() => (station?.songs ?? []).map(stationSong), [station?.songs]);
  const words = plain(query).split(/\s+/).filter(Boolean);
  const songs = useMemo(() => words.length ? all.filter(song => { const text = plain(`${song.title} ${song.artist} ${song.album ?? ""}`); return words.every(word => text.includes(word)); }) : all, [all, query]);
  const listed = stations?.find(item => item.id === id);
  const shown = station ?? listed;
  useWash({ colors: shown && [shown.cover.accent, shown.cover.paper, shown.cover.accent] });
  if (!shown) return <Loading page={{ failed, retry: () => retry(n => n + 1) }} label="Station" />;
  const saved = listed?.saved ?? shown.saved;
  const save = () => toggleStation(client, id).then(now => notify(now ? "Saved to Your Library" : "Removed from Your Library"), () => notify("Couldn’t update your library."));
  return <Songs screen={screen} songs={songs} onward
    footer={!station ? <Loading page={{ failed, retry: () => retry(n => n + 1) }} label="Songs" /> : !songs.length && (query || !waiting) ? <Text style={[s.muted, { paddingHorizontal: 16 }]}>{query ? "No matches." : "No songs here yet."}</Text> : null}
    header={(play, playable) => <View style={[s.section, { paddingHorizontal: 16 }]}>
      <CollectionHeader cover={shown.cover} title={shown.title} byline="Mint"
        meta={[stationKind(shown), station && plural(station.total, "song"), station?.durationSec && length(station.durationSec)].filter(Boolean).join(" · ")}
        description={[shown.subtitle, shown.description].filter(Boolean).join(/[.!?]$/.test(shown.subtitle) ? " " : ". ")}
        disabled={!playable} onPlay={() => play()} onShuffle={() => play(true)}>
        <LikeButton on={saved} label={saved ? `Remove ${shown.title} from Your Library` : `Save ${shown.title} to Your Library`} disabled={offline} onPress={save} size={26} style={[headerStyles.icon, offline && { opacity: 0.4 }]} />
        {waiting > 0 && <Text style={[s.muted, { flex: 1 }]}>{songs.length ? `Finding ${waiting} more…` : "Filling this station…"}</Text>}
      </CollectionHeader>
      <SearchPill value={query} onChange={setQuery} placeholder={`Search in ${shown.title}`} />
    </View>} />;
}

const st = themed(() => ({
  heading: { color: c.text, fontSize: 34, fontWeight: "900", letterSpacing: -1, paddingHorizontal: 8, paddingTop: 4 },
  shelf: { color: c.text, fontSize: 22, fontWeight: "800", letterSpacing: -0.4, paddingHorizontal: 8, paddingTop: 24, paddingBottom: 4 },
  name: { color: c.text, fontSize: 15, fontWeight: "700", marginTop: 8 },
  line: { color: c.muted, fontSize: 13, marginTop: 2 },
}));
