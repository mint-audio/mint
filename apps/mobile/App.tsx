import "./src/services/polyfills";
import { HERE } from "./src/desktop/bridge";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, Alert, AppState, Pressable, StatusBar, StyleSheet, View } from "react-native";
import { Text } from "./src/ui/text";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { SafeAreaProvider, SafeAreaView, useSafeAreaInsets } from "react-native-safe-area-context";
import NetInfo from "@react-native-community/netinfo";
import { restore, share, type SavedEntry, type SavedSession } from "./src/services/client";
import { isMetered } from "./src/services/network";
import { likeOutbox, unreachable } from "./src/services/transport";
import { colors as c, styles as themed, worn } from "./src/ui/theme";
import { health, CrashScreen } from "./src/services/health";
import Welcome from "./src/screens/WelcomeScreen";
import Navigation, { type Shared } from "./src/navigation/RootNavigator";
import { remote } from "./src/features/player/remote";
import { usePlayer } from "./src/features/player/usePlayer";
import { useDeviceSync } from "./src/features/settings/sync";
import { WindowFrame } from "./src/desktop/frame";
import { dropCarLists, keepCarLists, refreshCar } from "./src/features/car/host";
import { useDevicePlayback } from "./src/features/devices/playback";
import type { NativePlayer } from "./src/features/player/engine";
import { SocialProvider } from "./src/features/social/jam";
import { PeopleProvider } from "./src/features/social/people";
import { learnSources, recallSources } from "./src/features/sources";
import { ImportProvider } from "./src/features/catalog/imports";
import { downloadLists } from "./src/features/library/downloads";
import { downloadExtras } from "./src/features/library/extras";
import { allowMobileData, listSongs } from "./src/features/library/DownloadButton";
import { dress, gamePictures, serverTheme, useThemeVersion } from "./src/features/settings/theme";
import { isLight } from "@mint/client/theme";
import type { Track } from "./src/types";

type Account = ReturnType<typeof share>;

const reportCritical = (message: string) => health.error(message, { critical: true });
export default function App() {
  const [account, setAccount] = useState<Account | null>();
  const [notice, show] = useState("");
  /** Who the music kept on this phone belongs to, while nobody is signed in. */
  const [last, setLast] = useState<SavedEntry>();
  const ask = useCallback((entry: SavedEntry) => {
    setLast(entry);
    show(`Sign in again as ${entry.user.email} to keep your downloads.`);
    setAccount(null);
    remote.clearWidget();
    void refreshCar();
  }, []);
  const leave = useCallback(async (current: Account) => {
    setAccount(undefined);
    setLast(undefined);
    try { await current.logout(); show(""); }
    catch { show(`Could not clear local data. Check your ${HERE} storage.`); }
    remote.clearWidget();
    void refreshCar();
    setAccount(null);
  }, []);
  const enter = useCallback((session: SavedSession) => {
    const current: Account = share(session, () => {
      setAccount(undefined);
      void current.suspend().then(() => ask(session));
    });
    setAccount(current);
  }, [ask]);
  useEffect(() => {
    let active = true;
    Promise.all([restore(), dress()]).then(([entry]) => {
      if (!active) return;
      if (!entry) setAccount(null);
      else if (entry.token) enter({ ...entry, token: entry.token });
      else ask(entry);
    }).catch(() => { if (active) { show("Could not restore your session."); setAccount(null); } });
    return () => { active = false; };
  }, [enter, ask]);
  useThemeVersion();
  return <CrashScreen><GestureHandlerRootView style={{ flex: 1, backgroundColor: c.bg }}><SafeAreaProvider style={{ backgroundColor: c.bg }}><WindowFrame>
    <StatusBar barStyle={isLight(worn()) ? "dark-content" : "light-content"} />
    {account ? <Listener account={account} leave={leave} /> :
      <SafeAreaView style={{ flex: 1, justifyContent: "center" }}>
        {account === undefined ? <ActivityIndicator color={c.mint} /> : <Welcome enter={enter} notice={notice} last={last} />}
      </SafeAreaView>}
  </WindowFrame></SafeAreaProvider></GestureHandlerRootView></CrashScreen>;
}

function Listener({ account, leave }: { account: Account; leave(account: Account): void }) {
  const { client } = account, version = useThemeVersion();
  useState(() => recallSources(client));
  useEffect(() => { void gamePictures(client); }, [client, version]);
  useEffect(() => { void client.request<{ theme: unknown }>("/api/themes/server").then(({ theme }) => serverTheme(theme), () => { /* Asked again on the next start. */ }); }, [client]);
  const [offline, setOffline] = useState(false);
  const [downloads, setDownloads] = useState(account.downloads);
  const [message, show] = useState("");
  const [undo, setUndo] = useState<() => void>(), [offer, setOffer] = useState("Undo");
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const insets = useSafeAreaInsets();
  const notify = useCallback((text: string, undo?: () => void, label = "Undo") => {
    clearTimeout(timer.current);
    show(text);
    setUndo(() => undo); setOffer(label);
    timer.current = setTimeout(() => show(""), undo ? 6000 : 3300);
  }, []);
  useEffect(() => () => clearTimeout(timer.current), []);
  // Playback problems are worth fixing, so the server hears about them too.
  const problem = useCallback((text: string, quiet = false) => {
    health.error(text, { where: "player" });
    if (!quiet) notify(text);
  }, [notify]);
  const player = usePlayer(client, problem);
  useEffect(() => health.connect(client), [client]);
  const fetchSong = useCallback(async (track: Track, spare?: number) => { await account.download(track, spare); setDownloads(account.downloads()); }, [account]);
  const removeSong = useCallback(async (track: Track) => { await account.remove(track); setDownloads(account.downloads()); }, [account]);
  const [source] = useState(() => listSongs(client));
  const [lists] = useState(() => downloadLists({
    read: client.read, write: client.write, saved: account.downloads, songs: source.songs, download: fetchSong, size: account.songSize, remove: removeSong, notify,
  }));
  const [extras] = useState(() => downloadExtras({
    read: client.read, write: client.write, request: path => client.request(path), tracks: account.downloads, cover: account.cover,
    covers: () => lists.lists().map(list => list.thumb), offline: () => !!client.offline?.(), ready: lists.ready,
  }));
  useEffect(() => () => { lists.stop(); source.stop(); extras.stop(); }, [lists, source, extras]);
  useEffect(() => { void refreshCar(); }, [client]);
  useEffect(() => {
    // Nothing on the screen waits for these.
    const timer = setTimeout(() => void keepCarLists(client), 15000);
    const app = AppState.addEventListener("change", state => { if (state === "active") void keepCarLists(client); });
    return () => { clearTimeout(timer); app.remove(); dropCarLists(); };
  }, [client]);
  const [liked, setLiked] = useState(() => new Set(client.read<string[]>("likes") ?? []));
  const revision = useRef(0);
  const change = useCallback((id: string, on: boolean) => {
    revision.current++;
    const next = new Set(client.read<string[]>("likes") ?? []);
    if (on) next.add(id); else next.delete(id);
    client.write("likes", [...next]);
    setLiked(next);
  }, [client]);
  const outbox = useMemo(() => likeOutbox(client, (id, on) =>
    client.request<void>(`/api/music/likes/${encodeURIComponent(id)}`, on ? "PUT" : "DELETE"),
    (id, on) => { change(id, !on); notify("Mint couldn't save that like."); }), [client, change, notify]);
  const sync = useCallback(async () => {
    try {
      await outbox.flush();
      const version = revision.current;
      const data = await client.request<{ likes: string[] }>("/api/music/preferences");
      void account.flushHistory();
      if (revision.current !== version) return;
      const next = new Set(data.likes);
      for (const [id, on] of Object.entries(outbox.pending())) {
        if (on) next.add(id); else next.delete(id);
      }
      client.write("likes", [...next]);
      setLiked(old => old.size === next.size && [...next].every(id => old.has(id)) ? old : next);
    } catch { /* Keep the last confirmed library and pending intents while unreachable. */ }
  }, [account, client, outbox]);
  useEffect(() => {
    let connected = true, unavailable = false, metered = false, generation = 0;
    function availability(down: boolean) {
      unavailable = down;
      account.setOffline(down);
      setOffline(down);
      lists.connection(!down, metered);
      extras.wake();
    }
    /** `quiet` only asks whether Mint is there, after another request found nothing. */
    async function probe(quiet = false) {
      if (!connected) return;
      const epoch = quiet ? generation : ++generation;
      try {
        learnSources(client, await client.request("/api/browser-auth/session"));
      } catch (error) {
        if (epoch === generation && unreachable(error)) availability(true);
        return;
      }
      if (epoch !== generation) return;
      if (quiet && !unavailable) return;
      availability(false);
      await sync();
    }
    let checking = false;
    account.onLost(() => {
      if (checking) return;
      checking = true;
      void probe(true).finally(() => { checking = false; });
    });
    const unsubscribe = NetInfo.addEventListener(state => {
      // A self-hosted Mint instance can be reachable on Wi-Fi without internet.
      connected = state.isConnected !== false && state.type !== "none";
      const expensive = isMetered(state);
      // Pause until the server answers on the new connection.
      if (connected && expensive !== metered) lists.connection(false, metered = expensive);
      if (connected) void probe();
      else { generation++; availability(true); }
    });
    const app = AppState.addEventListener("change", state => { if (state === "active") void probe(); });
    const retry = setInterval(() => {
      lists.wake();
      extras.wake();
      // Offline is checked in the background too: only a connected car keeps this timer running there.
      if (AppState.currentState !== "active" && !unavailable) return;
      if (unavailable || Object.keys(outbox.pending()).length || account.pendingPlays().length) void probe();
    }, 30000);
    return () => {
      generation++; account.onLost(() => {}); unsubscribe(); app.remove(); clearInterval(retry);
      // A car can carry on without the app, and nothing would tell it when the connection is back.
      account.setOffline(false);
    };
  }, [account, sync, outbox, lists, extras]);
  const like = useCallback((track: Track, want?: boolean) => {
    const on = want ?? !client.read<string[]>("likes")?.includes(track.id);
    outbox.set(track.id, on);
    change(track.id, on);
    void outbox.flush().then(() => { if (on) lists.refresh({ kind: "likes" }); lists.refresh({ kind: "auto" }); });
    notify(on ? "Saved to Liked Songs" : "Removed from Liked Songs");
  }, [client, change, outbox, notify, lists]);
  const playing = player.current;
  useEffect(() => remote.onLike(() => { if (playing) like(playing); }), [playing, like]);
  useEffect(() => { remote.setLiked(playing ? liked.has(playing.id) : null); }, [playing, liked]);
  const download = useCallback(async (track: Track) => {
    if (account.downloads().some(t => t.id === track.id)) return true;
    if (lists.needsWifi() && !client.offline?.() && !await allowMobileData()) return false;
    lists.unskip(track);
    notify("Downloading…");
    await fetchSong(track);
    extras.add(track);
    return true;
  }, [account, client, lists, extras, fetchSong, notify]);
  const remove = useCallback(async (track: Track) => {
    lists.skip(track);
    await removeSong(track);
  }, [lists, removeSong]);
  const removeDownloads = useCallback(async () => {
    lists.clear();
    try { await account.removeAll(); } finally { setDownloads(account.downloads()); }
  }, [account, lists]);
  const logout = useCallback((gone?: boolean) => gone ? void leave(account) : Alert.alert("Sign out of Mint?", `Downloads and unsynced changes will be removed from this ${HERE}.`, [
    { text: "Cancel", style: "cancel" }, { text: "Sign out", style: "destructive", onPress: () => leave(account) },
  ]), [account, leave]);
  useDeviceSync({ client, player, offline, notify });
  // What the app shows and controls: this phone, or the device that is playing.
  const active = useDevicePlayback({ client, player: player as NativePlayer, offline, notify });
  const screen: Shared = { client, ...active, notify, logout, offline, downloads, download, downloadSize: account.size, removeDownloads, lists, remove, liked, like };
  return <PeopleProvider client={client} offline={offline} notify={notify}><SocialProvider player={player} client={client} offline={offline} notify={notify}>
    <ImportProvider client={client} player={active.player} notify={notify} report={reportCritical}><Navigation key={version} screen={screen} /></ImportProvider>
    {!!message && <View pointerEvents={undo ? "auto" : "none"} style={[s.toast, { top: insets.top + 10 }]}>
      <Text accessibilityLiveRegion="polite" style={{ color: c.text, fontWeight: "600", flexShrink: 1 }}>{message}</Text>
      {undo && <Pressable accessibilityRole="button" hitSlop={14} onPress={() => { show(""); undo(); }}>
        <Text style={{ color: c.mint, fontWeight: "700" }}>{offer}</Text></Pressable>}
    </View>}
  </SocialProvider></PeopleProvider>;
}
const s = themed(() => ({
  toast: { position: "absolute", alignSelf: "center", maxWidth: "92%", flexDirection: "row", alignItems: "center", gap: 14, backgroundColor: c.raised,
    borderRadius: 22, paddingVertical: 14, paddingHorizontal: 20, borderWidth: 1, borderColor: c.line, elevation: 8 },
}));
