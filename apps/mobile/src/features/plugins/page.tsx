// One page of a feature, with everything Mint says itself: loading, silence, gone, too new.
import React, { useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { AppState, Pressable, RefreshControl, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { readScreen, screenHead, screenWash, type FeatureButton, type Screen } from "@mint/client/feature-ui";
import { FEATURE_GONE, FEATURE_NEWER, FEATURE_OFFLINE, featureScreenPath, featureSilent, isAppPage, type Feature } from "@mint/client/features";
import type { ScreenProps } from "../../types";
import { useWide } from "../../hooks/useRoom";
import { PageMoves, usePageScroll } from "../../ui/pageHeader";
import { Button } from "../../ui/primitives";
import { Text } from "../../ui/text";
import { colors as c } from "../../ui/theme";
import { useWash } from "../../ui/wash";
import { isAdmin } from "../sources";
import { Blocks, ButtonView, MoreButton, Titled } from "./blocks";
import { isGone, says, useFeature, useFeatureData, useFeatureLook, useLate } from "./load";
import { f } from "./styles";
import { FeatureSurface, useSurface } from "./surface";
import { useStage } from "../apps/stage";

/** A page with code of the plugin's own opens over the app, and this one makes room for it. */
function Opens({ screen, feature, page, item }: { screen: ScreenProps; feature: Feature; page: string; item?: string }) {
  const { able, open } = useStage(), { back } = screen, latest = useRef({ back, open });
  latest.current = { back, open };
  useEffect(() => { if (able) { latest.current.open({ feature: feature.id, page, item }); latest.current.back(); } }, [able, feature.id, page, item]);
  return <ScrollView contentContainerStyle={f.page}>{!able && <Said title={screen.offline ? FEATURE_OFFLINE : "Open Mint in a browser to see this page."} label="Go back" press={back} />}</ScrollView>;
}

function Loading() {
  return <View accessible accessibilityLabel="Loading" style={{ gap: 14 }}><View style={[f.skeleton, { width: 220, height: 220, alignSelf: "center", marginBottom: 10 }]} /><View style={[f.skeleton, { width: "70%", height: 34 }]} />
    {[0, 1, 2].map(row => <View key={row} style={[f.skeleton, { height: 60 }]} />)}</View>;
}
export function Said({ title, label, press }: { title: string; label: string; press(): void }) {
  return <View accessibilityLiveRegion="polite" style={[f.center, { paddingVertical: 96 }]}><Text accessibilityRole="header" style={[f.heading, f.middle, { marginBottom: 10 }]}>{title}</Text><Button label={label} onPress={press} /></View>;
}
/** Something is shown, but the newest didn't come. */
export function Quietly({ error, again }: { error: unknown; again(): void }) {
  return <View style={[f.inline, { flexWrap: "wrap", marginBottom: 14, gap: 8 }]}><Text style={f.note}>{says(error)}</Text><Pressable accessibilityRole="button" accessibilityLabel="Try again" onPress={again} style={f.again}><Text style={f.strong}>Try again</Text></Pressable></View>;
}
const Gone = ({ screen }: { screen: ScreenProps }) => <Said title={FEATURE_GONE} label="Go to Home" press={() => screen.go({ kind: "home" })} />;

/** The page takes its colours from its own picture, as an album does, or else from the feature. */
function Wash({ picture, colors: [from, to] }: { picture?: string; colors: readonly [string, string] }) {
  useWash({ uri: picture, colors: [from, to, from] });
  return null;
}
function PageMenu({ screen: { more }, admin }: { screen: Screen; admin: FeatureButton[] }) {
  const { run, feature } = useSurface(), all = [...more, ...admin];
  return all.length ? <MoreButton title={feature.name} buttons={all} run={index => void run.press(`more:${index}`, all[index]!.tap)} /> : null;
}

function One({ screen, feature, page, item, turn }: { screen: ScreenProps; feature: Feature; page: string; item?: string; turn(page: string, item?: string): void }) {
  const look = useFeatureLook(), place = item ? `${page}/${item}` : page, { top } = useSafeAreaInsets(), wide = useWide(), scroll = usePageScroll(), [pulled, setPulled] = useState(false);
  const { data, error, waiting, busy, reload, set } = useFeatureData<Screen | null>({ client: screen.client, path: featureScreenPath(feature.id, page, item, look), key: `${feature.id}/${place}`, id: feature.id, place, read: readScreen });
  const late = useLate(waiting), every = data?.refresh, calm = feature.pages.find(one => one.id === page)?.admin ?? false;
  useEffect(() => { if (!busy) setPulled(false); }, [busy]);
  useEffect(() => {
    if (!every) return;
    const timer = setInterval(() => { if (AppState.currentState === "active") reload(); }, Math.max(5, every) * 1000);
    return () => clearInterval(timer);
    // `reload` only counts up.
  }, [every, place]);
  const around = (children: ReactNode, start: number) => <ScrollView {...scroll} automaticallyAdjustKeyboardInsets keyboardShouldPersistTaps="handled" contentContainerStyle={[f.page, { paddingTop: start }]}
    refreshControl={<RefreshControl tintColor={c.mint} progressViewOffset={top} refreshing={pulled} onRefresh={() => { setPulled(true); reload(); }} />}>{children}</ScrollView>;
  if (isGone(error)) return around(<Gone screen={screen} />, 0);
  if (!data) return around(late ? <Loading /> : waiting ? null : <Said title={screen.offline ? FEATURE_OFFLINE : error ? says(error) : featureSilent(feature.name)} label="Try again" press={reload} />, 12);
  const wash = screenWash(data, feature.colors), hero = data.blocks.some(({ kind }) => kind === "hero"), head = hero ? null : screenHead(data), start = top + (wide ? 64 : hero ? 12 : 66);
  // The pages of administrators are behind the same dots, for them alone.
  const admin = isAdmin(screen.client) ? feature.pages.filter(one => one.admin && one.id !== page).map((one): FeatureButton => ({ label: one.name, icon: one.icon, tone: "plain", tap: { do: "page", page: one.id } })) : [];
  const menu = data.more.length + admin.length > 0 ? <PageMenu screen={data} admin={admin} /> : undefined;
  return <FeatureSurface screen={screen} feature={feature} from={{ place: "page", page, item }} show={set} reload={reload} turn={turn}>
    {!calm && <Wash picture={wash.picture && screen.client.url(wash.picture)} colors={wash.colors} />}
    {around(<>
      {!!error && !screen.offline && <Quietly error={error} again={reload} />}
      {data.newer ? <Said title={FEATURE_NEWER} label="Try again" press={reload} /> : <>
        {head && <Titled text={head.title} top={start} style={[f.inline, { gap: 12, marginBottom: 20 }] as object}><View style={f.grow}><Text accessibilityRole="header" style={[f.title, { marginBottom: 0 }]}>{head.title}</Text>{!!head.text && <Text style={[f.note, { marginTop: 4 }]}>{head.text}</Text>}</View>{head.button && <ButtonView button={head.button} at="head" />}{menu}</Titled>}
        <Blocks blocks={head?.blocks ?? data.blocks} menu={menu} lead top={start} />
      </>}
    </>, start)}
  </FeatureSurface>;
}

/** Tabs change the page in place, so that going back leaves the feature. */
export function FeaturePages({ screen }: { screen: ScreenProps }) {
  const { id, page = "", item } = screen.route, feature = useFeature(id), [at, setAt] = useState<{ page: string; item?: string }>({ page, item }), moves = useContext(PageMoves);
  // An administrator looks after it also while their own is off.
  if (!feature || !feature.on && !feature.pages.some(one => one.admin && one.id === at.page)) return <ScrollView contentContainerStyle={f.page}><Gone screen={screen} /></ScrollView>;
  const first = at.page || feature.pages.find(({ menu, admin }) => menu && !admin)?.id || "";
  if (isAppPage(feature, first)) return <Opens key={`${first}/${at.item ?? ""}`} screen={screen} feature={feature} page={first} item={at.item} />;
  return <One key={`${id}/${first}/${at.item ?? ""}`} screen={screen} feature={feature} page={first} item={at.item} turn={(next, inside) => { const to = { page: next, item: inside }; setAt(to); moves?.turn(to); }} />;
}
