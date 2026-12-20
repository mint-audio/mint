import { DevicesSheet } from "../features/devices/DevicesSheet";
import { useLook } from "../hooks/useLook";
import { useSheet } from "../ui/sheets";
import { JamButton, JamSheet } from "../features/social/JamSheet";
import { JamReactions } from "../features/social/JamReactions";
import { HostCard } from "../features/host/HostCard";
import { useHosted } from "../features/host/session";
import React, { useContext, useRef, useState } from "react";
import { JamContext } from "../features/social/jam";
import { Pressable, ScrollView, StyleSheet, useWindowDimensions, View } from "react-native";
import { Text } from "../ui/text";
import Reanimated, { useAnimatedStyle, withSpring } from "react-native-reanimated";
import { DragArea, usePlayerSheet } from "../ui/playerSheet";
import { cast } from "../features/devices/cast";
import { BeatCover, useSongShape } from "../features/player/SongShape";
import { SongVideoSwitch, useMusicVideo, VideoScreen, type VideoClock } from "../features/player/MusicVideo";
import { ListMusic, Quote } from "../ui/icons";
import { Art, ArtistLine } from "../ui/primitives";
import { colors, styles as themed, tint } from "../ui/theme";
import { DeviceButton, PlaybackControls } from "../ui/player";
import { LikeButton } from "../ui/likeButton";
import { Stage } from "../ui/looks";
import { SeekControl } from "../ui/player";
import type { ScreenProps } from "../types";
import type { NativePlayer } from "../features/player/engine";
import { type PlayerSection, LastQueue, LyricsView, Queue } from "../features/player/panels";
import { FeaturePanels, useFeatureTab } from "../features/plugins/panel";
import { HostLogo } from "../ui/primitives";
import { useWide } from "../hooks/useRoom";

type View_ = "song" | PlayerSection;
const HostIcon = ({ size, color }: { size: number; color: string }) => <HostLogo size={size} color={color} />;
const tabs: { key: Exclude<View_, "song">; label: string; icon: (props: { size: number; color: string }) => React.ReactNode }[] = [
  { key: "lyrics", label: "Lyrics", icon: Quote },
  { key: "queue", label: "Up next", icon: ListMusic },
];

/** Artwork, or one panel in its place; the controls never move. Tap a tab again to go back to the artwork. */
export default function PlayerScreen(props: ScreenProps & {
  section?: PlayerSection;
  /** The bar at the top, with something in place of its title. */
  header(middle?: React.ReactNode): React.ReactNode;
}) {
  const { client, like, liked, go, section, header } = props;
  const p = props.player as NativePlayer;
  const track = p.current;
  const songRef = useRef(p);
  songRef.current = p;
  // Only for the song playing on this phone, and only while the player is open. A video pauses the song, which in a Jam is everyone's.
  const open = usePlayerSheet().visible, inJam = !!useContext(JamContext)?.jam;
  const video = useMusicVideo(client, open && !p.device && !inJam && !props.offline ? track?.id : undefined);
  const { look } = useLook();
  const shape = useSongShape(client, open ? track?.id : undefined);
  const [clock, setClock] = useState<VideoClock>();
  const { width, height } = useWindowDimensions(), wide = useWide();
  const [chosen, setView] = useState<View_>(section ?? (track || wide ? "song" : "host"));
  // What a plugin adds can go away while it is open.
  const extra = useFeatureTab(), host = useHosted(), view = chosen === "feature" && !extra || chosen === "host" && !host ? "song" : chosen;
  // As large as fits between the bar at the top and the title.
  const [room, setRoom] = useState(height * 0.42);
  // A wide window shows the artwork and a panel side by side.
  const art = wide ? Math.min(width / 2 - 120, room - 24, 560) : Math.min(width - 48, room - 16, 368);
  const { playing } = p;
  const cover = useAnimatedStyle(() => ({ transform: [{ scale: withSpring(playing || !look.coverShrinks ? 1 : 0.86, { damping: 14, stiffness: 180 }) }] }), [playing, look.coverShrinks]);
  const sheet = useSheet();
  const devices = () => sheet(close => <DevicesSheet screen={props} close={close} />);
  const jam = () => sheet(close => <JamSheet go={go} close={close} />);
  const pick = (key: View_) => setView(old => old === key ? "song" : key);
  if (!track) return <View style={s.flex}>
    {header()}
    <ScrollView contentContainerStyle={s.loose}>
      <Text style={s.emptyTitle}>Nothing playing</Text>
      <Text style={s.emptyText}>{host ? `Pick a song, or let the ${host.name} start something.` : "Pick a song to start."}</Text>
      <LastQueue p={p} client={client} />
      <HostCard screen={props} still={!open} />
    </ScrollView>
  </View>;
  const on = liked.has(track.id);
  const heart = <LikeButton on={on} label={on ? `Remove ${track.title} from Liked Songs` : `Save ${track.title} to Liked Songs`}
    onPress={() => like(track)} color={colors.strong} style={s.like} />;
  const panel = !wide && view !== "song", side = wide && view === "song" ? "lyrics" : view;
  const beside = side === "lyrics" ? <LyricsView client={client} p={p} go={go} />
    : side === "feature" ? <FeaturePanels screen={props} />
    : side === "queue" ? <Queue p={p} client={client} notify={props.notify} saved={props.offline && !p.device ? new Set(props.downloads.map(t => t.id)) : undefined} />
    : <ScrollView style={s.flex} contentContainerStyle={s.panel} keyboardShouldPersistTaps="handled"><HostCard screen={props} still={!open} /></ScrollView>;
  // The controls drive whatever is on screen: the video or the song.
  const shown: NativePlayer = video.showing && !panel && clock ? { ...p, ...clock, preview: undefined } : p;
  return <View style={[s.flex, wide && s.wide]}><View style={[s.flex, wide && { maxWidth: 720 }]}>
    {header(!panel && video.offered && <SongVideoSwitch video={video} />)}
    {panel ? <View style={s.flex}>
      <DragArea style={s.mini}>
        <Pressable accessibilityRole="button" accessibilityLabel="Show artwork" onPress={() => setView("song")} style={[s.flex, s.miniInfo]}>
          <Art uri={client.url(track.thumb)} size={56} radius={6} />
          <View style={s.flex}>
            <Text numberOfLines={1} style={s.miniTitle}>{track.title}</Text>
            <ArtistLine explicit={track.explicit} style={s.miniArtist}>{track.artist}</ArtistLine>
          </View>
        </Pressable>
        {heart}
      </DragArea>
      {beside}
    </View> : <DragArea style={s.stage} onLayout={event => setRoom(event.nativeEvent.layout.height)}>
      {video.showing ? <VideoScreen key={track.id} client={client} song={songRef} trackId={track.id} width={width} onClock={setClock} onLeave={() => video.choose(false)} />
        : <Reanimated.View style={cover}><BeatCover p={p} shape={shape} active={open && look.coverBeat && !cast.state.speaker} size={art}>
          <Stage size={art} playing={playing}>{size => <View style={[s.cover, { width: size, height: size }]}><Art uri={client.url(track.thumb)} size={size} radius={12} /></View>}</Stage>
        </BeatCover></Reanimated.View>}
      {(video.preparing || video.failed) && <Text style={s.videoNote}>{video.preparing ? "Getting the video…" : "The video isn’t available right now."}</Text>}
    </DragArea>}
    <View style={s.dock}>
      <JamReactions open={open} buttons={!panel} />
      {!panel && <DragArea style={s.identity}>
        <View style={s.flex}>
          <Text numberOfLines={1} style={s.title}>{track.title}</Text>
          <ArtistLine explicit={track.explicit} onPress={track.artistId ? () => go({ kind: "artist", id: track.artistId, title: track.artist }) : undefined}
            style={s.artist}>{track.artist}</ArtistLine>
        </View>
        {heart}
      </DragArea>}
      <SeekControl key={`${track.id}:${p.index}:${shown === p}`} p={shown} shape={shown === p ? shape : null} />
      <PlaybackControls p={shown} />
      <View style={s.tabs}>
        {/* With a plugin’s tab in the row there is no room for a name; the colour says it plays elsewhere. */}
        <DeviceButton p={p} onPress={devices} named={wide || !extra} />
        <JamButton onPress={jam} />
        <View style={s.flex} />
        {[tabs[0], ...host ? [{ key: "host" as const, label: host.name, icon: HostIcon }] : [], tabs[1], ...extra ? [{ key: "feature" as const, ...extra }] : []].map(({ key, label, icon: Icon }) => {
          const active = side === key;
          return <Pressable key={key} accessibilityRole="tab" accessibilityLabel={label} accessibilityState={{ selected: active }}
            onPress={() => pick(key)} style={({ pressed }) => [s.tab, active && s.tabOn, pressed && { opacity: 0.6 }]}>
            <Icon size={26} color={active ? colors.onStrong : key === "lyrics" && p.sing !== undefined && !p.device ? colors.mint : colors.strong} />
          </Pressable>;
        })}
      </View>
    </View>
    {/* Out of sight it would still ask for the lyrics of every song. */}
  </View>{wide && <View style={[s.flex, s.beside]}>{(open || side !== "lyrics") && beside}</View>}</View>;
}

export const s = themed(() => ({
  flex: { flex: 1, minWidth: 0 },
  wide: { flexDirection: "row", justifyContent: "center", gap: 32, paddingHorizontal: 40, paddingBottom: 20 },
  beside: { maxWidth: 760, paddingTop: 48 },
  loose: { padding: 16, paddingTop: 32, gap: 8 },
  stage: { flex: 1, alignItems: "center", justifyContent: "center", paddingHorizontal: 24 },
  videoNote: { position: "absolute", bottom: 4, color: tint(0.8), fontSize: 13, fontWeight: "600" },
  cover: { borderRadius: 12, shadowColor: "#000", shadowOpacity: 0.55, shadowRadius: 28, shadowOffset: { width: 0, height: 18 }, elevation: 16 },
  mini: { flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 20, paddingVertical: 10 },
  miniInfo: { flexDirection: "row", alignItems: "center", gap: 12 },
  miniTitle: { color: colors.strong, fontSize: 16, fontWeight: "700" },
  miniArtist: { color: tint(0.7), fontSize: 14, marginTop: 2 },
  panel: { paddingHorizontal: 20, paddingBottom: 16, gap: 12 },
  dock: { paddingHorizontal: 20, paddingTop: 8, paddingBottom: 8, gap: 6 },
  identity: { flexDirection: "row", alignItems: "center", gap: 12, marginBottom: 4 },
  title: { color: colors.strong, fontSize: 24, lineHeight: 30, fontWeight: "800", letterSpacing: -0.4 },
  artist: { color: tint(0.72), fontSize: 18, marginTop: 2 },
  like: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center", backgroundColor: tint(0.12) },
  tabs: { flexDirection: "row", alignItems: "center", gap: 8, marginTop: 10, marginLeft: -10, marginRight: -8 },
  tab: { width: 52, height: 48, alignItems: "center", justifyContent: "center", borderRadius: 24 },
  tabOn: { backgroundColor: colors.strong },
  emptyTitle: { color: colors.text, fontSize: 28, fontWeight: "800", textAlign: "center" },
  emptyText: { color: colors.muted, fontSize: 15, textAlign: "center", marginBottom: 16 },
}));
