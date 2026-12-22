// Everything kept on this phone: albums and playlists, artists, then every song. Offline, Home and Search show it too.
import { HERE } from "../desktop/bridge";
import { useEffect, useMemo, useState } from "react";
import { Alert, FlatList, Pressable, StyleSheet, View } from "react-native";
import { Image } from "expo-image";
import { Switch } from "../ui/switch";
import { Text } from "../ui/text";
import Ionicons from "@expo/vector-icons/Ionicons";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { plural } from "@mint/client/library";
import type { ScreenProps } from "../types";
import { offlineSearch } from "../services/transport";
import { SearchPill } from "../ui/primitives";
import { colors as c, styles as themed } from "../ui/theme";
import { CoverCard, Shelf } from "../ui/cards";
import { TrackRow } from "../ui/rows";
import { Play } from "../features/discover/SongList";
import { AUTO_LIMIT, downloadArtists } from "../features/library/downloads";
import { sizeText, statusText, useDownloadLists } from "../features/library/DownloadButton";

export function Downloads(screen: ScreenProps) {
  const { client, go, player, downloads, route: { kind, id: artist } } = screen;
  const { top } = useSafeAreaInsets();
  const [query, setQuery] = useState("");
  const lists = useDownloadLists(screen.lists);
  const own = useMemo(() => kind === "downloads" && artist ? downloads.filter(t => t.artist === artist) : downloads, [downloads, kind, artist]);
  const artists = useMemo(() => downloadArtists(downloads), [downloads]);
  const tracks = useMemo(() => query.trim() ? offlineSearch(own, query) : own, [own, query]);
  const browse = !query.trim() && (kind !== "downloads" || !artist) && kind !== "search";
  return <FlatList data={tracks} windowSize={9} keyExtractor={t => t.id} keyboardDismissMode="on-drag" keyboardShouldPersistTaps="handled"
    contentContainerStyle={[s.page, kind === "home" && { paddingTop: top + 20 }]}
    renderItem={({ item, index }) => <TrackRow screen={screen} track={item} swipe onPress={() => player.play(tracks, index)} />}
    ListHeaderComponent={<>
      {kind !== "downloads" && <Text accessibilityRole="header" style={s.title}>{kind === "home" ? "Your downloads" : "Search downloads"}</Text>}
      {!!own.length && <SearchPill value={query} onChange={setQuery} placeholder="Find a downloaded song" />}
      {browse && !!lists.lists().length && <Shelf title="Albums and playlists">
        {lists.lists().map(list => <CoverCard key={`${list.kind}:${list.id}`} title={list.title} subtitle={statusText(lists.status(list)!)}
          uri={client.url(list.thumb)} liked={list.kind === "likes"} onPress={() => go({ kind: list.kind, id: list.id, title: list.title })} />)}
      </Shelf>}
      {browse && artists.length > 1 && <Shelf title="Artists">
        {artists.map(({ name, songs, thumb }) => <CoverCard key={name} round title={name} subtitle={plural(songs, "song")}
          uri={client.url(thumb)} onPress={() => go({ kind: "downloads", id: name, title: name })} />)}
      </Shelf>}
      {browse && kind === "downloads" && <Storage {...screen} />}
      {browse && !!tracks.length && <Text accessibilityRole="header" style={s.heading}>Songs</Text>}
      <View style={s.play}><Play screen={screen} tracks={tracks} /></View>
    </>}
    ListEmptyComponent={<View style={s.empty}>
      <Ionicons name="cloud-download-outline" size={58} color={c.mint} />
      <Text style={s.text}>{query ? "No matches in Downloads." : artist ? "No downloaded songs by this artist."
        : `${screen.offline ? "Nothing is downloaded yet. When you're back online, tap" : "Tap"} Download on an album or playlist, or hold a song, to listen without a connection.`}</Text>
    </View>} />;
}

/** Space used, Remove all, songs kept by themselves, and whether downloads wait for Wi-Fi. */
function Storage({ client, downloads, downloadSize, removeDownloads, notify, lists }: ScreenProps) {
  const [size, setSize] = useState<number>();
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    downloadSize().then(bytes => { if (live) setSize(bytes); }, () => { if (live) setSize(undefined); });
    return () => { live = false; };
  }, [downloads, downloadSize]);
  const [saved, setSaved] = useState<number>();
  useEffect(() => { client.saved?.size().then(setSaved, () => {}); }, [client]);
  async function clearSaved() {
    setSaved(0);
    await client.saved!.clear();
    await Image.clearDiskCache().catch(() => false);
    notify("Cleared");
  }
  const some = downloads.length > 0 || lists.lists().length > 0;
  function remove() {
    Alert.alert("Remove all downloads?", `Your playlists and Liked Songs stay. Only the copies on this ${HERE} go.`, [
      { text: "Cancel", style: "cancel" },
      { text: "Remove all", style: "destructive", onPress: () => {
        setBusy(true);
        void removeDownloads().then(() => notify("Downloads removed"), () => notify("Couldn't remove everything. Try again.")).finally(() => setBusy(false));
      } },
    ]);
  }
  const auto = lists.status({ kind: "auto" });
  function keepReady(on: boolean) {
    if (on || !auto?.total) return void lists.setAuto(on);
    Alert.alert("Turn this off?", `Songs Mint saved by itself are removed from this ${HERE}. Downloads you chose stay.`, [
      { text: "Cancel", style: "cancel" },
      { text: "Turn off", style: "destructive", onPress: () => void lists.setAuto(false).catch(() => notify("Couldn't remove everything. Try again.")) },
    ]);
  }
  return <View style={s.storage}>
    {some && <View style={s.row}>
      <Text style={[s.label, s.grow]}>{`${plural(downloads.length, "song")}${size ? ` · ${sizeText(size)}` : ""}`}</Text>
      <Pressable accessibilityRole="button" accessibilityLabel="Remove all downloads" disabled={busy} onPress={remove} hitSlop={8}
        style={({ pressed }) => (pressed || busy) && { opacity: 0.5 }}><Text style={s.remove}>{busy ? "Removing…" : "Remove all"}</Text></Pressable>
    </View>}
    <View style={s.row}>
      <View style={[s.grow, s.about]}>
        <Text style={s.label}>Keep music ready offline</Text>
        <Text style={s.note}>{auto?.state === "wifi" ? "Waiting for Wi-Fi" : auto?.state === "saving" ? `Saving songs · ${auto.total} ready`
          : auto?.total ? `${statusText({ ...auto, state: "saved" })} ready` : `Liked and recent songs on Wi-Fi, up to ${AUTO_LIMIT / 1e9} GB`}</Text>
      </View>
      <Switch accessibilityLabel="Keep music ready offline" trackColor={{ true: c.mint }} value={!!auto} onValueChange={keepReady} />
    </View>
    {!!client.saved && <View style={s.row}>
      <View style={[s.grow, s.about]}>
        <Text style={s.label}>{`Saved as you listen${saved ? ` · ${sizeText(saved)}` : ""}`}</Text>
        <Text style={s.note}>Recent songs, covers and pages, so they open faster</Text>
      </View>
      <Pressable accessibilityRole="button" accessibilityLabel="Clear what was saved as you listen" onPress={() => void clearSaved().catch(() => notify("Couldn't clear everything. Try again."))} hitSlop={8}
        style={({ pressed }) => pressed && { opacity: 0.5 }}><Text style={s.clear}>Clear</Text></Pressable>
    </View>}
    <View style={s.row}>
      <Text style={[s.label, s.grow]}>Download on Wi-Fi only</Text>
      <Switch accessibilityLabel="Download on Wi-Fi only" trackColor={{ true: c.mint }} value={lists.wifiOnly()} onValueChange={lists.setWifiOnly} />
    </View>
  </View>;
}

const s = themed(() => ({
  page: { paddingHorizontal: 20, paddingBottom: 32 },
  title: { color: c.text, fontSize: 34, fontWeight: "800", letterSpacing: -1, paddingBottom: 18 },
  heading: { color: c.text, fontSize: 22, fontWeight: "800", letterSpacing: -0.5, marginTop: 36 },
  storage: { marginTop: 24, paddingHorizontal: 16, paddingVertical: 8, borderRadius: 16, backgroundColor: c.surface },
  row: { flexDirection: "row", alignItems: "center", gap: 12, minHeight: 44 },
  grow: { flex: 1 },
  label: { color: c.text, fontSize: 15, fontWeight: "600" },
  about: { paddingVertical: 6, gap: 2 },
  note: { color: c.muted, fontSize: 13 },
  clear: { color: c.mint, fontSize: 15, fontWeight: "700" },
  remove: { color: c.danger, fontSize: 15, fontWeight: "700" },
  play: { marginHorizontal: -16 },
  empty: { alignItems: "center", gap: 16, padding: 24 },
  text: { fontSize: 16, color: c.text, fontWeight: "600", textAlign: "center" },
}));
