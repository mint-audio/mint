// The wide window: the library at the side, the player along the bottom, and lyrics, the DJ or the queue beside the
// page. Everything in them is the phone's own; only the arrangement is different.
import React, { createContext, useContext, useMemo, useState } from "react";
import { FlatList, Pressable, ScrollView, StyleSheet, View } from "react-native";
import Slider from "@react-native-community/slider";
import { Disc3, Heart, ListMusic, Maximize2, PictureInPicture2, Plus, Quote, Repeat, Repeat1, Shuffle, SkipBack, SkipForward, Users, Volume2, VolumeX, X } from "../ui/icons";
import { LIKED_COLORS } from "@mint/client/home";
import type { LibraryFilter } from "@mint/client/library";
import { LinearGradient } from "expo-linear-gradient";
import type { Route, ScreenProps } from "../types";
import { Art, ArtistLine, HostLogo, MintMark, PlaylistArt } from "../ui/primitives";
import { Avatar, usePeople } from "../features/social/avatar";
import { AssistantButton } from "../features/help/assistant";
import { clock, DeviceButton, PlayButton, Transport } from "../ui/player";
import { colors as c, styles as themed, tint, worn } from "../ui/theme";
import { hasItems, PlaceItem, skin, word } from "../ui/looks";
import { LikeButton } from "../ui/likeButton";
import { MintCover } from "../ui/cover";
import { Text } from "../ui/text";
import { useSheet } from "../ui/sheets";
import { over, onRightClick, PANEL, SIDEBAR } from "../hooks/useRoom";
import { playlists } from "../features/library/data";
import { ItemMenu } from "../features/library/ItemMenu";
import { filters, useEntries, type Entry } from "../screens/LibraryScreen";
import { FeaturePanels, useFeatureTab } from "../features/plugins/panel";
import { FeatureSideRows, isOpen } from "../features/plugins/places";
import { useFeatures } from "../features/plugins/load";
import { mainPlaces, featurePlaces } from "@mint/client/features";
import type { WordKey } from "@mint/client/theme";
import { FEATURE_GLYPHS } from "../features/plugins/icons";
import { LyricsView, Queue, type PlayerSection } from "../features/player/panels";
import type { NativePlayer } from "../features/player/engine";
import { HostCard } from "../features/host/HostCard";
import { useHosted } from "../features/host/session";
import { DevicesSheet } from "../features/devices/DevicesSheet";
import { JamButton, JamSheet } from "../features/social/JamSheet";
import { useStage } from "../features/apps/stage";
import { desktop } from "../desktop/bridge";
import { TITLE_BAR } from "../desktop/frame";
import { useLivePlayer } from "./live";
import type { Shell, TabName } from "./RootNavigator";

/** What is open beside the page, shared between the player bar and the panel. */
export const PanelContext = createContext<{ open?: PlayerSection; toggle(section?: PlayerSection): void }>({ toggle() {} });

export type Place = { name: TabName; label: string; icon: typeof Disc3; on: boolean; press(): void };

/** Some themes have a sidebar and player bar darker than their pages, with words of their own in them. */
const words = () => { const look = skin(); return look?.ink ? { text: look.ink, muted: look.quiet ?? look.ink, lit: look.labelOn.color as string } : { text: c.text, muted: c.muted, lit: c.mint }; };

/** Home, Search, Mix, then the library itself. */
export function Sidebar({ shell, places, go, open }: { shell: Shell; places: Place[]; go(route: Route): void; /** The plugin's page that is open. */ open?: Route }) {
  const { client, liked, offline, notify } = shell, me = usePeople()?.me;
  const sheet = useSheet(), stage = useStage(), look = skin(), w = words(), features = useFeatures(), marked = featurePlaces(features).some(place => isOpen(place, open));
  const [filter, setFilter] = useState<LibraryFilter>("all"), [revision, refresh] = useState(0), [creating, setCreating] = useState(false);
  // Something may have been saved, made or renamed on the page that was just left.
  const here = places.findIndex(place => place.on);
  const { entries, folders } = useEntries(shell, { revision: revision * 10 + here, filter });
  const screen = { ...shell, route: { kind: "library" as const }, go, back() {}, actions() {} } as ScreenProps;
  const menu = (entry: Entry) => sheet(close => <ItemMenu entry={entry} folders={folders} screen={screen} refresh={() => refresh(value => value + 1)} close={close} />);
  async function create() {
    if (creating) return;
    setCreating(true);
    try {
      const { id } = await client.request<{ id: string }>(playlists, "POST", { title: "New playlist", description: "" });
      refresh(value => value + 1);
      go({ kind: "playlist", id, title: "New playlist" });
    } catch (error) { notify(error instanceof Error ? error.message : "Couldn’t create the playlist."); }
    finally { setCreating(false); }
  }
  const main = stage.able ? mainPlaces(features).map(({ feature, page, name, icon }) => ({ name: page.id as WordKey, label: name, icon: FEATURE_GLYPHS[icon], on: stage.sound?.feature === feature.id, press: () => stage.open({ feature: feature.id, page: page.id }) })) : [];
  const people = { name: "people" as WordKey, label: "People", icon: Users, on: open?.kind === "people" || open?.kind === "member", press: () => go({ kind: "people", title: "People" }) };
  const rows = [...places.slice(0, 2), people, ...main, ...places.slice(2)];
  return <View style={[st.sidebar, look?.dock, { paddingTop: TITLE_BAR + 4 }]}>
    <View style={st.brand}><MintMark size={26} /><Text style={st.brandText}>{worn().app.name || "Mint"}</Text></View>
    <View accessibilityRole="tablist" style={{ gap: 2 }}>
      {rows.map(({ name, label, icon: Icon, on: focused, press }) => { const on = focused && !marked && (name as string === "people" || !people.on); return <Pressable key={name} accessibilityRole="tab" accessibilityLabel={label} accessibilityState={{ selected: on }} onPress={press}
        style={state => [st.place, on && st.placeOn, over(state) && !on && { backgroundColor: tint(0.06) }]}>
        {hasItems(name) ? <PlaceItem place={name} size={24} /> : <Icon size={21} color={on ? w.lit : w.muted} strokeWidth={2.1} />}
        <Text numberOfLines={1} style={[st.placeText, { color: on ? w.text : w.muted }]}>{word(name, label)}</Text>
      </Pressable>; })}
      <FeatureSideRows go={go} styles={st} colors={w} open={open} />
    </View>
    <View style={st.rule} />
    <View style={st.head}>
      <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 6 }} style={{ flex: 1 }}>
        {filters.filter(({ id }) => id !== "all").map(({ id, label }) => <Pressable key={id} accessibilityRole="button" accessibilityState={{ selected: filter === id }} onPress={() => setFilter(filter === id ? "all" : id)}
          style={[st.filter, filter === id && { backgroundColor: c.mint }]}><Text style={[st.filterText, filter === id && { color: c.ink }]}>{label}</Text></Pressable>)}
      </ScrollView>
      <Pressable accessibilityRole="button" accessibilityLabel="Create playlist" accessibilityState={{ busy: creating }} disabled={offline || creating} onPress={() => void create()} style={state => [st.add, over(state) && { backgroundColor: tint(0.1) }]}><Plus size={19} color={w.text} /></Pressable>
    </View>
    <FlatList data={entries} style={{ flex: 1 }} contentContainerStyle={{ paddingBottom: 12 }} windowSize={5} initialNumToRender={14} keyExtractor={entry => entry.key}
      ListHeaderComponent={filter === "all" || filter === "playlists" ? <Pressable accessibilityRole="button" accessibilityLabel="Liked Songs" onPress={() => go({ kind: "likes", title: "Liked Songs" })} style={state => [st.entry, over(state) && { backgroundColor: tint(0.06) }]}>
        <LinearGradient colors={LIKED_COLORS} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={st.heart}><Heart size={18} color="#fff" fill="#fff" /></LinearGradient>
        <View style={st.words}><Text numberOfLines={1} style={st.name}>Liked Songs</Text><Text numberOfLines={1} style={st.sub}>{liked.size} songs</Text></View>
      </Pressable> : null}
      renderItem={({ item: entry }) => <Pressable accessibilityRole="button" accessibilityLabel={`${entry.title}, ${entry.subtitle}`} onPress={() => go(entry.route)} {...onRightClick(() => menu(entry))}
        style={state => [st.entry, over(state) && { backgroundColor: tint(0.06) }]}>
        {entry.cover ? <MintCover cover={entry.cover} size={42} radius={7} /> : entry.covers?.length ? <PlaylistArt uris={entry.covers.map(url => client.url(url)!)} size={42} radius={7} />
          : <Art uri={entry.artworkUrl ? client.url(entry.artworkUrl) : undefined} size={42} round={entry.kind === "artist"} radius={7} />}
        <View style={st.words}><Text numberOfLines={1} style={st.name}>{entry.title}</Text><Text numberOfLines={1} style={st.sub}>{entry.subtitle}</Text></View>
      </Pressable>} />
    <View style={[st.head, { paddingVertical: 10 }]}>
      <Pressable accessibilityRole="button" accessibilityLabel="Settings" onPress={() => go({ kind: "settings", title: "Settings" })} style={state => [st.me, over(state) && { backgroundColor: tint(0.06) }]}>
        <Avatar person={{ userId: client.user.id, name: me?.name || client.user.name || client.user.email || "?" }} />
        <Text numberOfLines={1} style={[st.name, { flexShrink: 1 }]}>{me?.name || client.user.name || "You"}</Text>
      </Pressable>
      <AssistantButton />
    </View>
  </View>;
}

const PANELS = { lyrics: "Lyrics", queue: "Up next", feature: "More" } as const;

export function SidePanel({ shell, go }: { shell: Shell; go(route: Route): void }) {
  const { open, toggle } = useContext(PanelContext), p = useLivePlayer() as NativePlayer;
  const screen = useMemo(() => ({ ...shell, player: p, route: { kind: "player" as const }, go, back() {}, actions() {} }) as ScreenProps, [shell, p, go]);
  const extra = useFeatureTab(), host = useHosted();
  if (!open || open === "feature" && !extra || open === "host" && !host) return null;
  const title = open === "feature" ? extra!.label : open === "host" ? host!.name : PANELS[open];
  return <View style={[st.panel, !skin()?.ink && skin()?.dock, { paddingTop: TITLE_BAR + 4 }]}>
    <View style={[st.head, { paddingHorizontal: 18, paddingBottom: 6 }]}>
      <Text accessibilityRole="header" style={st.panelTitle}>{title}</Text>
      <Pressable accessibilityRole="button" accessibilityLabel={`Close ${title}`} onPress={() => toggle()} style={state => [st.add, over(state) && { backgroundColor: tint(0.1) }]}><X size={19} color={c.text} /></Pressable>
    </View>
    {open === "host" ? <ScrollView contentContainerStyle={{ paddingHorizontal: 18, paddingBottom: 20 }}><HostCard screen={screen} /></ScrollView>
      : open === "feature" ? <FeaturePanels screen={screen} />
      : open === "queue" ? <Queue p={p} client={shell.client} notify={shell.notify} saved={shell.offline && !p.device ? new Set(shell.downloads.map(track => track.id)) : undefined} />
      : p.current ? <LyricsView client={shell.client} p={p} go={go} /> : <Text style={[st.sub, { color: c.muted, padding: 18, fontSize: 14 }]}>Play a song to see its lyrics.</Text>}
  </View>;
}

export function PlayerBar({ shell, go, expand }: { shell: Shell; go(route: Route): void; expand(): void }) {
  const p = useLivePlayer() as NativePlayer, { client, liked, like } = shell, track = p.current, look = skin(), w = words();
  const { open, toggle } = useContext(PanelContext), sheet = useSheet(), extra = useFeatureTab(), host = useHosted();
  const on = !!track && liked.has(track.id), off = !track;
  const screen = { ...shell, route: { kind: "player" as const }, go, back() {}, actions() {} } as ScreenProps;
  const art = track?.thumb ? client.url(track.thumb) : undefined;
  return <View style={[st.bar, look?.dock]}>
    <View style={st.left}>
      {track ? <>
        <Pressable accessibilityRole="button" accessibilityLabel="Open the player" onPress={expand}><Art uri={art} size={58} radius={8} /></Pressable>
        <View style={[st.words, { flexGrow: 0, flexBasis: "auto" }]}>
          <Text numberOfLines={1} style={st.song} onPress={track.albumId ? () => go({ kind: "album", id: track.albumId, title: track.album }) : expand}>{track.title}</Text>
          {p.device ? <Text numberOfLines={1} style={[st.sub, { color: w.lit, fontWeight: "700" }]}>Playing on {p.device.name}</Text>
            : <ArtistLine explicit={track.explicit} style={st.sub} onPress={track.artistId ? () => go({ kind: "artist", id: track.artistId, title: track.artist }) : undefined}>{track.artist || track.album || "Unknown artist"}</ArtistLine>}
        </View>
        <LikeButton on={on} label={on ? `Remove ${track.title} from Liked Songs` : `Save ${track.title} to Liked Songs`} onPress={() => like(track)} color={w.muted} size={19} style={st.small} />
      </> : <Text style={st.sub}>Nothing playing</Text>}
    </View>
    <View style={st.middle}>
      <View style={st.buttons}>
        <Transport icon={Shuffle} label={p.shuffle ? "Shuffle on" : "Shuffle off"} active={p.shuffle} color={p.shuffle ? w.lit : w.muted} size={18} disabled={off} onPress={() => p.configure({ shuffle: !p.shuffle })} />
        <Transport icon={SkipBack} label="Previous track" color={w.text} size={20} fill disabled={off} onPress={p.previous} />
        <PlayButton p={p} />
        <Transport icon={SkipForward} label="Next track" color={w.text} size={20} fill disabled={off} onPress={p.next} />
        <Transport icon={p.repeat === 1 ? Repeat1 : Repeat} label={["Repeat off", "Repeat one", "Repeat all"][p.repeat]} active={p.repeat > 0} color={p.repeat > 0 ? w.lit : w.muted} size={18} disabled={off} onPress={() => p.configure({ repeat: (p.repeat + 1) % 3 })} />
      </View>
      <Seek key={`${track?.id}:${p.index}`} p={p} />
    </View>
    <View style={[st.left, { justifyContent: "flex-end", gap: 0 }]}>
      <Transport icon={Quote} label="Lyrics" active={open === "lyrics"} color={open === "lyrics" ? w.lit : w.muted} size={18} disabled={off} onPress={() => toggle("lyrics")} />
      {host && <Transport label={host.name} active={open === "host"} onPress={() => toggle("host")}><HostLogo size={20} color={open === "host" ? w.lit : w.muted} /></Transport>}
      <Transport icon={ListMusic} label="Up next" active={open === "queue"} color={open === "queue" ? w.lit : w.muted} size={19} onPress={() => toggle("queue")} />
      {extra && <Transport icon={extra.icon} label={extra.label} active={open === "feature"} color={open === "feature" ? w.lit : w.muted} size={19} onPress={() => toggle("feature")} />}
      <JamButton size={19} ink={w.muted} onPress={() => sheet(close => <JamSheet go={go} close={close} />)} />
      <DeviceButton p={p} size={19} ink={w.muted} onPress={() => sheet(close => <DevicesSheet screen={screen} close={close} />)} />
      <Transport icon={p.volume ? Volume2 : VolumeX} label={p.volume ? "Mute" : "Turn the sound back on"} color={w.muted} size={19} onPress={() => p.configure({ volume: p.volume ? 0 : 70 })} />
      <Slider accessibilityLabel="Volume" style={{ width: 72, height: 24 }} minimumTrackTintColor={w.text} maximumTrackTintColor={c.line} thumbTintColor={w.text} maximumValue={100} value={p.volume} onValueChange={volume => p.configure({ volume: Math.round(volume) })} />
      {desktop ? <Transport icon={PictureInPicture2} label="Small window" color={w.muted} size={18} onPress={() => desktop!.window({ small: true })} /> : null}
      <Transport icon={Maximize2} label="Open the player" color={w.muted} size={17} disabled={off} onPress={expand} />
    </View>
  </View>;
}

function Seek({ p }: { p: NativePlayer }) {
  const [draft, setDraft] = useState<number>(), shown = draft ?? p.position, w = words();
  return <View style={st.seek}>
    <Text style={[st.time, { textAlign: "right" }]}>{clock(shown)}</Text>
    <Slider accessibilityLabel="Seek" disabled={!p.duration} style={{ flex: 1, height: 20 }} minimumTrackTintColor={w.text} maximumTrackTintColor={c.line} thumbTintColor={w.text}
      value={Math.min(shown, p.duration || shown)} maximumValue={p.duration || 1} onSlidingStart={setDraft} onValueChange={value => { if (draft !== undefined) { setDraft(value); p.preview?.(value); } }}
      onSlidingComplete={value => { p.preview?.(null); p.seek(value); setDraft(undefined); }} />
    <Text style={st.time}>{p.duration ? clock(p.duration) : "–:––"}</Text>
  </View>;
}

const st = themed(() => ({
  sidebar: { width: SIDEBAR, backgroundColor: c.surface, borderRightWidth: StyleSheet.hairlineWidth, borderRightColor: c.line, paddingHorizontal: 10 },
  brand: { flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 10, paddingBottom: 16, marginTop: -26 },
  brandText: { color: words().text, fontSize: 19, fontWeight: "800", letterSpacing: -0.4 },
  place: { flexDirection: "row", alignItems: "center", gap: 14, height: 42, borderRadius: 10, paddingHorizontal: 12 },
  placeOn: { backgroundColor: tint(0.09) },
  placeText: { fontSize: 15, fontWeight: "700" },
  rule: { height: StyleSheet.hairlineWidth, backgroundColor: c.line, marginVertical: 12, marginHorizontal: 8 },
  head: { flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 4, paddingBottom: 8 },
  filter: { height: 30, paddingHorizontal: 12, borderRadius: 15, justifyContent: "center", backgroundColor: tint(0.08) },
  filterText: { color: words().text, fontSize: 12.5, fontWeight: "600" },
  add: { width: 32, height: 32, borderRadius: 16, alignItems: "center", justifyContent: "center" },
  entry: { flexDirection: "row", alignItems: "center", gap: 12, padding: 7, borderRadius: 10 },
  heart: { width: 42, height: 42, borderRadius: 7, alignItems: "center", justifyContent: "center" },
  words: { flex: 1, minWidth: 0 },
  name: { color: words().text, fontSize: 14, fontWeight: "600" },
  sub: { color: words().muted, fontSize: 12.5, marginTop: 2 },
  me: { flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 10, padding: 4, borderRadius: 22 },
  panel: { width: PANEL, backgroundColor: c.surface, borderLeftWidth: StyleSheet.hairlineWidth, borderLeftColor: c.line },
  panelTitle: { flex: 1, color: c.text, fontSize: 19, fontWeight: "800", letterSpacing: -0.4 },
  bar: { height: 88, flexDirection: "row", alignItems: "center", gap: 20, paddingHorizontal: 16, backgroundColor: c.surface, borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: c.line },
  left: { flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 12 },
  middle: { flex: 1, minWidth: 260, maxWidth: 640, alignItems: "center" },
  song: { color: words().text, fontSize: 14.5, fontWeight: "700" },
  small: { width: 36, height: 36, borderRadius: 18, alignItems: "center", justifyContent: "center" },
  buttons: { flexDirection: "row", alignItems: "center", gap: 2, height: 48 },
  seek: { alignSelf: "stretch", flexDirection: "row", alignItems: "center", gap: 10, marginTop: -2 },
  time: { width: 40, color: words().muted, fontSize: 11.5, fontVariant: ["tabular-nums"] },
}));
