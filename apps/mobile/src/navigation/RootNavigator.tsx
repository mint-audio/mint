import React, { createContext, useContext, useEffect, useMemo, useRef } from "react";
import { Platform, Pressable, StyleSheet, View } from "react-native";
import { Text } from "../ui/text";
import { DarkTheme, NavigationContainer, StackActions, type NavigatorScreenParams } from "@react-navigation/native";
import { useFocusEffect, useIsFocused } from "@react-navigation/native";
import { createNativeStackNavigator, type NativeStackScreenProps } from "@react-navigation/native-stack";
import { createBottomTabNavigator, type BottomTabBarProps, type BottomTabScreenProps } from "@react-navigation/bottom-tabs";
import { ChevronDown, Home, Library as LibraryIcon, MoreHorizontal, Search } from "../ui/icons";
import { SafeAreaView, useSafeAreaInsets } from "react-native-safe-area-context";
import * as Haptics from "expo-haptics";
import type { AddSong, RemoveSong, Route, ScreenProps, Track } from "../types";
import { BackButton, HEADER, PageHeader, PageHeaderContext, PageMoves, usePageHeader } from "../ui/pageHeader";
import { sharePage } from "../ui/share";
import { colors as c, styles as themed } from "../ui/theme";
import { SheetHost, useSheet } from "../ui/sheets";
import { Actions } from "../ui/trackActions";
import { RouteScreen } from "../screens";
import PlayerScreen from "../screens/NowPlayingScreen";
import type { PlayerSection } from "../features/player/panels";
import type { HomeData } from "../features/discover/data";
import { LiveContext, useLivePlayer } from "./live";
import { IncomingLinks } from "./links";
import { PanelContext, PlayerBar, Sidebar, SidePanel } from "./Wide";
import { useDesktop } from "../desktop/useDesktop";
import { Companions } from "../features/plugins/companion";
import { BesideContext, PANEL, SIDEBAR, useWide } from "../hooks/useRoom";
import { LookProvider } from "../hooks/useLook";
import { useReduceMotion } from "../hooks/useReduceMotion";
import { useQuiet } from "../hooks/useQuiet";
import { pageWash } from "@mint/client/home";
import { Wash, WashContext, type WashLook } from "../ui/wash";
import { MiniPlayer } from "../ui/player";
import { FeatureNewsHost } from "../features/plugins/bell";
import { Frame, hasItems, PlaceItem, skin, word } from "../ui/looks";
import { health } from "../services/health";
import { DevicesSheet } from "../features/devices/DevicesSheet";
import type { NativePlayer } from "../features/player/engine";
import { useImportStore } from "../features/catalog/imports";
import { useHostSession } from "../features/host/session";
import { useSocialPlayer } from "../features/social/jam";
import { PlanHost } from "../features/plan/PlanHost";
import { AssistantProvider } from "../features/help/assistant";
import { SoundMini, StageProvider } from "../features/apps/AppStage";
import { FEATURE_GLYPHS } from "../features/plugins/icons";
import { useFeatures } from "../features/plugins/load";
import { mainPlaces } from "@mint/client/features";
import type { WordKey } from "@mint/client/theme";
import { StageRoom, useStage } from "../features/apps/stage";
import { DragArea, PlayerLayer, PlayerSheetProvider, usePlayerSheet } from "../ui/playerSheet";

export type StackParams = { Page: Route };

export type TabName = "home" | "search" | "library";

export type Tabs = { [K in TabName]: NavigatorScreenParams<StackParams> | undefined };



export const Tab = createBottomTabNavigator<Tabs>();

export const Stack = createNativeStackNavigator<StackParams>();

export type Shared = Omit<ScreenProps, "route" | "go" | "back" | "actions"> & { remove(track: Track): Promise<void> };

export type Shell = Shared & {
  /** Push a page onto the visible tab's stack. Set by the tab bar, which knows the focused stack. */
  push: React.RefObject<(route: Route) => void>;
  openPlayer(section?: PlayerSection): void;
};

/** For pages: changes when the song or the library does, not as the song plays. */
export const Context = createContext<Shell | null>(null);

export const theme = () => ({ ...DarkTheme, colors: { ...DarkTheme.colors, primary: c.mint, background: c.bg, card: c.bg, text: c.text, border: c.line } });

export const titles: Partial<Record<Route["kind"], string>> = {
  imports: "Import music", likes: "Liked Songs", settings: "Settings", sources: "Where songs come from", plan: "Your plan", help: "Help",
  downloads: "Downloads", devices: "Devices", playlists: "Playlists", history: "Listening history",
  plugins: "Plugins", social: "Jams & Blends", member: "Profile", people: "People", search: "Search", report: "Report a problem",
};

export const roots: string[] = ["home", "search", "library"];

/** Pages whose hero already shows the title, like the web's collection and catalog pages. */
export const heroPages: string[] = ["likes", "playlist", "blend", "album", "song", "sharedPlaylist", "artist", "stations", "station", "mix", "plugin"];

/** Opens the track menu sheet for a song. */
function useTrackActions(shared: Shell, current: React.RefObject<ScreenProps | undefined>) {
  const sheet = useSheet();
  const remove = shared.remove;
  return React.useCallback((track?: Track, add?: AddSong, from?: RemoveSong) => sheet(track
    ? close => <Actions screen={current.current!} track={track} add={add} remove={remove} from={from} close={close} /> : null), [sheet, remove, current]);
}

export function useScreenActions(select: ScreenProps["actions"], back: () => void, go: (next: Route) => void) {
  return useMemo(() => ({ back, go, actions: select }), [back, go, select]);
}

export function Page(props: NativeStackScreenProps<StackParams, "Page">) {
  const { kind, title } = props.route.params, place = kind as TabName;
  return <Frame title={title ?? (tabLabels[place] ? word(place, tabLabels[place]) : titles[kind] ?? "")}><PageBody {...props} /></Frame>;
}

function PageBody({ navigation, route: { params: route } }: NativeStackScreenProps<StackParams, "Page">) {
  const now = useContext(Context)!, covered = usePlayerSheet().visible;
  const focused = useIsFocused() && !covered;
  // A page nobody sees keeps what it last showed, and catches up when it is back.
  const seen = useRef(now);
  if (focused) seen.current = now;
  const shared = seen.current;
  useFocusEffect(React.useCallback(() => { health.screen(route.kind); }, [route.kind]));
  const current = React.useRef<ScreenProps>(undefined);
  const select = useTrackActions(shared, current);
  const { openPlayer } = shared;
  const go = React.useCallback((next: Route) => {
    if (next.kind === "player") openPlayer(next.id as PlayerSection | undefined);
    else if (roots.includes(next.kind)) {
      navigation.popToTop();
      navigation.getParent()?.navigate(next.kind as TabName);
    } else navigation.push("Page", next);
  }, [navigation, openPlayer]);
  const actions = useScreenActions(select, navigation.goBack, go);
  const screen = useMemo(() => ({ ...shared, route, ...actions }), [shared, route, actions]);
  current.current = screen;
  const insets = useSafeAreaInsets();
  const [look, setLook] = React.useState<WashLook>();
  // Colour always comes from music: what this page shows, else what is playing, else what was played lately.
  const { client, player } = shared;
  const thumb = player.current?.thumb;
  const heard = useMemo(() => {
    const recent = client.read<HomeData>("get:/api/music/home")?.quickPicks?.flatMap(tile => tile.imageUrl ? [tile.imageUrl] : []) ?? [];
    return [thumb, ...recent].flatMap(url => url ? [client.url(url)] : []);
  }, [client, thumb]);
  const art = look?.uri ?? (look?.colors ? undefined : heard[0]);
  const wash = (moving: boolean) => <Wash uri={art} under={heard.find(url => url !== art)} colors={look?.colors ?? pageWash(route.kind)} moving={moving && focused} />;
  // The colour runs on behind the dock; the page itself stops above it.
  const page = { flex: 1, paddingBottom: useContext(DockHeight) };
  const header = usePageHeader();
  const moves = useMemo(() => ({
    turn: (to: Pick<Route, "page" | "item">) => navigation.setParams(to),
    instead: (next: Route) => {
      if (!navigation.isFocused()) return go(next);
      const { routes, index } = navigation.getState(), before = routes[index - 1]?.params as Route | undefined;
      if (before?.kind === next.kind && before.id === next.id && before.page === next.page && before.item === next.item) navigation.goBack(); else navigation.replace("Page", next);
    },
  }), [navigation, go]);
  const body = useMemo(() => <RouteScreen {...screen} />, [screen]);
  const content = <PageHeaderContext.Provider value={header.page}><PageMoves.Provider value={moves}><WashContext.Provider value={setLook}>{body}</WashContext.Provider></PageMoves.Provider></PageHeaderContext.Provider>;
  // Artwork pages run up under the status bar; until the artwork is there, the page starts below the header.
  if (heroPages.includes(route.kind)) return <SafeAreaView edges={["left", "right"]} style={{ flex: 1, backgroundColor: c.bg }}>
    {wash(true)}
    <View style={[page, !header.title && { paddingTop: insets.top + HEADER }]}>{content}</View>
    <PageHeader y={header.page.y} title={header.title} back={actions.back} share={header.title ? sharePage(shared, route, header.title.text) : undefined} background={wash(false)} />
  </SafeAreaView>;
  return <SafeAreaView edges={route.kind === "home" ? ["left", "right"] : ["top", "left", "right"]} style={{ flex: 1, backgroundColor: c.bg }}>
    {wash(true)}
    {(!roots.includes(route.kind) || route.id) && <View style={s.header}>
      <BackButton onPress={actions.back} />
      <Text accessibilityRole="header" style={s.title} numberOfLines={1}>{route.title ?? titles[route.kind] ?? route.kind}</Text>
    </View>}
    <View style={page}>{content}</View>
  </SafeAreaView>;
}

export function Section({ route }: BottomTabScreenProps<Tabs, keyof Tabs>) {
  const still = useReduceMotion();
  return <Stack.Navigator screenOptions={{ headerShown: false, animation: still ? "fade" : "default", fullScreenGestureEnabled: true, contentStyle: { backgroundColor: c.bg } }}>
    <Stack.Screen name="Page" component={Page} initialParams={{ kind: route.name }} />
  </Stack.Navigator>;
}

/** Now Playing, inside the sliding player layer that covers the tabs. */
export const NowPlaying = React.memo(function NowPlaying({ shared }: { shared: Shell }) {
  const sheet = usePlayerSheet();
  const current = React.useRef<ScreenProps>(undefined);
  const select = useTrackActions(shared, current);
  const go = React.useCallback((next: Route) => {
    sheet.close();
    if (next.kind !== "player") shared.push.current?.(next);
  }, [sheet, shared]);
  const actions = useScreenActions(select, sheet.close, go);
  const screen = { ...shared, route: { kind: "player" as const }, ...actions };
  current.current = screen;
  const track = shared.player.current;
  const header = (middle?: React.ReactNode) => <DragArea style={s.npHeader}>
    <Pressable accessibilityRole="button" accessibilityLabel="Collapse now playing" onPress={sheet.close} style={s.npButton}>
      <ChevronDown size={28} color={c.text} strokeWidth={2} />
    </Pressable>
    {middle || <Text accessibilityRole="header" style={s.npTitle}>Now Playing</Text>}
    {track ? <Pressable accessibilityRole="button" accessibilityLabel={`More options for ${track.title}`}
      onPress={() => select(track)} style={s.npButton}>
      <MoreHorizontal size={24} color={c.text} strokeWidth={2} />
    </Pressable> : <View style={s.npButton} />}
  </DragArea>;
  return <SafeAreaView edges={["top", "left", "right", "bottom"]} style={{ flex: 1, backgroundColor: c.bg }}>
    <Wash uri={track?.thumb ? shared.client.url(track.thumb) : undefined} moving={sheet.visible} />
    <PlayerScreen key={sheet.section ?? "song"} {...screen} section={sheet.section} header={header} />
  </SafeAreaView>;
});

export const tabIcons = { home: Home, search: Search, library: LibraryIcon };

export const tabLabels = { home: "Home", search: "Search", library: "Your Library" };

/** How much of the page the dock covers. */
const DockHeight = React.createContext(0);

/** Mini player dock above the web's MobileNav: three destinations. */
export function Bar({ measure, opened, ...props }: BottomTabBarProps & { measure(height: number): void; /** The plugin whose page is open. */ opened?(plugin?: string): void }) {
  const shell = useContext(Context)!;
  const { player, client, offline, liked, like } = shell;
  const insets = useSafeAreaInsets();
  const sheet = useSheet(), stage = useStage(), look = skin(), wide = useWide(), features = useFeatures();
  const icon = (name: WordKey, Icon: typeof Home, on: boolean) => look?.plainTabs ? null : hasItems(name) ? <PlaceItem place={name} size={30} />
    : <Icon size={20} color={look ? (on ? look.labelOn.color ?? look.label.color : look.label.color) as string : on ? c.mint : c.muted} strokeWidth={2} />;
  const tab = props.state.routes[props.state.index];
  const stack = tab.state as { key?: string } | undefined;
  const navigate = (params: Route) => {
    if (stack?.key) props.navigation.dispatch({ ...StackActions.push("Page", params), target: stack.key });
    else props.navigation.navigate(tab.name, { screen: "Page", params, initial: false });
  };
  const go = (params: Route) => { if (roots.includes(params.kind) && !params.id) props.navigation.navigate(params.kind as TabName); else navigate(params); };
  shell.push.current = go;
  /** Goes to a tab, or to the first page of the one that is open. */
  const press = (route: typeof tab, focused: boolean) => {
    void Haptics.selectionAsync();
    const event = props.navigation.emit({ type: "tabPress", target: route.key, canPreventDefault: true });
    if (!focused && !event.defaultPrevented) props.navigation.navigate(route.name);
    else if (focused) props.navigation.dispatch({ ...StackActions.popToTop(), target: (route.state as { key?: string } | undefined)?.key });
  };
  const back = () => { const { state } = tab as { state?: { key?: string; index?: number } }; if (state?.index) props.navigation.dispatch({ ...StackActions.pop(), target: state.key }); };
  const buttons = Platform.OS === "web" ? <Buttons client={client} go={go} back={back} /> : null;
  useEffect(() => { if (wide) measure(0); }, [wide, measure]);
  // A plugin with a place of its own in the sidebar is marked there, not at the tab it was opened over.
  const pages = tab.state as { index?: number; routes: { params?: object }[] } | undefined, page = pages?.routes[pages.index ?? pages.routes.length - 1]?.params as Route | undefined, plugin = page?.kind === "plugin" ? page.id : undefined;
  useEffect(() => opened?.(plugin), [opened, plugin]);
  if (wide) return <>{buttons}<Sidebar shell={shell} go={go} open={page} places={props.state.routes.map((route, index) => {
    const name = route.name as TabName, on = props.state.index === index;
    return { name, label: tabLabels[name], icon: tabIcons[name], on, press: () => press(route, on) };
  })} /></>;
  return <View style={s.dock} onLayout={event => measure(event.nativeEvent.layout.height)}>
    {buttons}
    {offline && <Pressable style={s.offline} onPress={() => navigate({ kind: "downloads" })}>
      <Text style={{ color: c.mint, fontWeight: "600", fontSize: 13 }}>Offline · Open downloads</Text>
    </Pressable>}
    {stage.sound ? <SoundMini uri={client.url} /> : <MiniPlayer p={player as NativePlayer} client={client} liked={liked} like={like} expand={shell.openPlayer}
      openDevices={() => sheet(close => <DevicesSheet screen={{ ...shell, route: { kind: "player" }, go: navigate, back: () => {}, actions: () => {} }} close={close} />)} />}
    <View accessibilityRole="tablist" style={[s.nav, look?.dock, { paddingBottom: insets.bottom + (look ? 6 : 0) }]}>
      {props.state.routes.map((route, index) => {
        const name = route.name as TabName;
        const focused = props.state.index === index;
        const Icon = tabIcons[name];
        const page = <Pressable key={route.key} accessibilityRole="tab" accessibilityLabel={tabLabels[name]} accessibilityState={{ selected: focused }}
          onPress={() => press(route, focused)} style={[s.tab, look?.tab, focused && look?.tabOn]}>
          {icon(name, Icon, focused)}
          <Text numberOfLines={1} style={[s.tabLabel, { color: focused ? c.text : c.muted }, look?.label, focused && look?.labelOn]}>{word(name, tabLabels[name])}</Text>
        </Pressable>;
        // The main page of a plugin isn't a tab: it opens over all of them and stays there while they change. It sits where the web has it.
        return name !== "library" || !stage.able ? page : [...mainPlaces(features).map(({ feature, page: at, name: label, icon: sign }) => <Pressable key={`${feature.id}/${at.id}`} accessibilityRole="button" accessibilityLabel={label} onPress={() => { void Haptics.selectionAsync(); stage.open({ feature: feature.id, page: at.id }); }} style={[s.tab, look?.tab]}>
          {icon(at.id as WordKey, FEATURE_GLYPHS[sign], stage.sound?.feature === feature.id)}<Text numberOfLines={1} style={[s.tabLabel, { color: c.muted }, look?.label]}>{word(at.id as WordKey, label)}</Text></Pressable>), page];
      })}
    </View>
  </View>;
}

/** Follows the song as it plays, so the rest of the bar doesn't have to. */
function Buttons(props: Pick<Parameters<typeof useDesktop>[0], "client" | "go" | "back">) {
  useDesktop({ ...props, player: useLivePlayer() as NativePlayer });
  return null;
}

export function Listening() {
  const [height, measure] = React.useState(140), [open, opened] = React.useState<string>(), wide = useWide();
  return <DockHeight.Provider value={height}><Tab.Navigator tabBar={props => <Bar {...props} measure={measure} opened={opened} />}
    screenOptions={{ headerShown: false, tabBarHideOnKeyboard: true, tabBarPosition: wide ? "left" : "bottom", sceneStyle: { backgroundColor: c.bg } }}>
    {(["home", "search", "library"] as const).map(name => <Tab.Screen key={name} name={name} component={Section}
      options={{ title: tabLabels[name] }} />)}
  </Tab.Navigator><Beside above={height} open={open} /></DockHeight.Provider>;
}

/** What a plugin keeps beside the player stands above the dock, over every page. */
function Beside({ above, open }: { above: number; open?: string }) {
  const shell = useContext(Context)!, { push } = shell;
  return <Companions above={above} open={open} screen={{ ...shell, route: { kind: "player" }, go: route => push.current(route), back: () => {}, actions: () => {} }} />;
}

export default function Navigation({ screen }: { screen: Shared }) {
  return <PlayerSheetProvider><Shelled screen={screen} /></PlayerSheetProvider>;
}

const Pages = React.memo(function Pages({ ready }: { ready(now: true): void }) {
  const [colours] = React.useState(theme);
  return <NavigationContainer theme={colours} onReady={() => ready(true)}><Listening /></NavigationContainer>;
});

/** What pages show of the player. The rest, such as the position or the sound, is there when asked for but redraws nothing. */
const WATCHED = ["current", "playing", "loading", "device"] as const;

function Shelled({ screen }: { screen: Shared }) {
  const imports = useImportStore();
  const player = useSocialPlayer(screen.player, track => imports?.playerTrackChanged(track.id));
  const [ready, setReady] = React.useState(false);
  useHostSession(screen.client, { ...screen, player });
  const push = useRef<(route: Route) => void>(() => {});
  const sheet = usePlayerSheet();
  const wide = useWide(), [panel, setPanel] = React.useState<PlayerSection>();
  const panels = useMemo(() => ({ open: panel, toggle: (next?: PlayerSection) => setPanel(old => old === next ? undefined : next) }), [panel]);
  const { open } = sheet;
  // A wide window has room for these beside the page.
  const openPlayer = React.useCallback((section?: PlayerSection) => { if (wide && section) setPanel(section); else open(section); }, [wide, open]);
  const shell: Shell = { ...screen, player, push, openPlayer };
  const go = React.useCallback((route: Route) => push.current(route), []);
  const close = sheet.close, show = React.useCallback((route: Route) => { close(); go(route); }, [close, go]);
  const quiet = useQuiet({ ...shell, player: useQuiet(player as NativePlayer, WATCHED) }, ["client", "player", "offline", "downloads", "liked", "lists", "push", "openPlayer"]);
  return <Context.Provider value={quiet}><LiveContext.Provider value={shell}><LookProvider client={screen.client}><StageRoom><SheetHost><StageProvider screen={shell} go={go}>
    <AssistantProvider client={screen.client} offline={screen.offline} push={push}>
      {/* The same tree in both, so that resizing the window keeps the page that is open. */}
      <BesideContext.Provider value={wide ? SIDEBAR + (panel ? PANEL : 0) : 0}><PanelContext.Provider value={panels}><View style={{ flex: 1 }}>
        <View style={{ flex: 1, flexDirection: "row" }}><View style={{ flex: 1 }}><Pages ready={setReady} /></View>{wide && <SidePanel shell={quiet} go={go} />}</View>
        {wide && <PlayerBar shell={quiet} go={go} expand={open} />}
      </View></PanelContext.Provider></BesideContext.Provider>
    </AssistantProvider>
    <PlanHost client={screen.client} offline={screen.offline} signOut={() => screen.logout()} />
    <IncomingLinks ready={ready} />
    <FeatureNewsHost client={screen.client} notify={screen.notify} go={show} />
    {/* Out of sight it only follows the song, so it opens at once and costs nothing until then. */}
    <PlayerLayer><NowPlaying shared={sheet.visible ? shell : quiet} /></PlayerLayer>
  </StageProvider></SheetHost></StageRoom></LookProvider></LiveContext.Provider></Context.Provider>;
}

export const s = themed(() => ({
  header: { flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 16, minHeight: 58 },
  title: { fontWeight: "700", fontSize: 17, color: c.text, flex: 1, marginRight: 50, textAlign: "center" },
  npHeader: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, paddingHorizontal: 12, paddingTop: 16 },
  npButton: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center" },
  npTitle: { flex: 1, textAlign: "center", color: c.text, fontSize: 14, fontWeight: "700" },
  dock: { position: "absolute", left: 0, right: 0, bottom: 0 },
  offline: { minHeight: 36, alignItems: "center", justifyContent: "center", backgroundColor: c.surface },
  nav: { flexDirection: "row", alignItems: "center", justifyContent: "space-around", paddingHorizontal: 8,
    borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: c.line, backgroundColor: c.surface },
  tab: { flex: 1, minWidth: 0, minHeight: 64, alignItems: "center", justifyContent: "center", gap: 4, borderRadius: 12 },
  tabLabel: { fontSize: 10, fontWeight: "600" },
}));
