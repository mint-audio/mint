import React, { useState } from "react";
import { Alert, View } from "react-native";
import { Switch } from "../../ui/switch";
import { FEATURE_OFFLINE, featureErasePath, featurePageName, featureSettingsPath, readFeatureSettings, type Feature, type FeatureSettings as Mine } from "@mint/client/features";
import type { ScreenProps } from "../../types";
import { Text } from "../../ui/text";
import { colors as c } from "../../ui/theme";
import { s } from "../settings/styles";
import { Page, Row, useAction } from "../settings/ui";
import { isAdmin, learnSources } from "../sources";
import { SavedFields } from "./form";
import { FeatureGlyph } from "./icons";
import { useFeature, useFeatureData, useFeatures } from "./load";
import { Quietly } from "./page";
import { featureRoute } from "./surface";

const Flip = ({ label, value, disabled, flip }: { label: string; value: boolean; disabled: boolean; flip(on: boolean): void }) => <Switch accessibilityLabel={label} trackColor={{ true: c.mint }} value={value} disabled={disabled} onValueChange={flip} />;

function Card({ screen, feature }: { screen: ScreenProps; feature: Feature }) {
  const { client, notify, offline, go } = screen, at = featureSettingsPath(feature.id), { busy, run } = useAction(notify);
  const { data, error, reload, set } = useFeatureData<Mine>({ client, path: offline ? null : at, key: `settings:${feature.id}`, id: feature.id, place: "settings", read: readFeatureSettings });
  const put = async (body: unknown) => set(readFeatureSettings(await client.request(at, "PUT", body)));
  // Where it shows comes from the session.
  const session = async () => learnSources(client, await client.request("/api/browser-auth/session"));
  const turn = (change: { on?: boolean; notices?: boolean }) => void run(async () => { await put(change); await session().catch(() => {}); });
  const erase = () => Alert.alert(`Erase your data in ${feature.name}?`, `Everything ${feature.name} keeps about you goes away, with your settings and messages. This can’t be undone.`, [{ text: "Cancel", style: "cancel" },
    { text: "Erase", style: "destructive", onPress: () => void run(async () => { await client.request(featureErasePath(feature.id), "POST", {}); notify(`${feature.name} forgot you.`); reload(); await session().catch(() => {}); }) }]);
  const on = data?.on ?? feature.on, home = feature.pages.find(({ menu, admin }) => menu && !admin), care = isAdmin(client) ? feature.pages.filter(({ admin }) => admin) : [];
  return <View style={s.card}>
    <View style={[s.row, s.touch]}><FeatureGlyph icon={feature.icon} size={25} color={c.mint} /><Text style={[s.title, { flex: 1 }]}>{`Use ${feature.name}`}</Text><Flip label={`Use ${feature.name}`} value={on} disabled={busy || offline} flip={next => turn({ on: next })} /></View>
    {offline ? <Text style={s.note}>{FEATURE_OFFLINE}</Text> : !data && (error ? <Quietly error={error} again={reload} /> : <Text style={s.note}>Loading…</Text>)}
    {on && home && <Row title={`Open ${feature.name}`} onPress={() => go(featureRoute(feature, home.id))} />}
    {care.map(({ id }) => <Row key={id} title={featurePageName(feature, id) ?? `Look after ${feature.name}`} detail="Only administrators see this" onPress={() => go(featureRoute(feature, id))} />)}
    {data && on && <>
      {feature.notices && <View style={[s.row, s.touch]}><Text style={[s.name, { flex: 1 }]}>{`Messages from ${feature.name}`}</Text><Flip label={`Messages from ${feature.name}`} value={data.notices} disabled={busy || offline} flip={notices => turn({ notices })} /></View>}
      {data.fields.length > 0 && <View style={{ paddingVertical: 8 }}><SavedFields fields={data.fields} save={values => put({ values })} /></View>}
    </>}
    {data && data.knows.length > 0 && <View style={{ gap: 4 }}><Text style={s.name}>What it learns</Text>{data.knows.map(line => <Text key={line} style={s.note}>{line}</Text>)}</View>}
    {data && <Text accessibilityRole="button" accessibilityState={{ disabled: busy || offline }} onPress={busy || offline ? undefined : erase} style={[s.name, { color: c.danger, paddingVertical: 12 }, offline && s.disabled]}>Erase my data</Text>}
  </View>;
}
/** Settings → Plugins → one of them. */
export function FeatureSettings({ screen }: { screen: ScreenProps }) {
  const features = useFeatures(), one = useFeature(screen.route.id);
  if (one ?? features.length === 1) return <Page><Card screen={screen} feature={one ?? features[0]!} /></Page>;
  return <Page><View style={s.card}>{features.map(feature => <Row key={feature.id} title={feature.name} detail={feature.on ? undefined : "Off"} glyph={<FeatureGlyph icon={feature.icon} size={23} color={c.mint} />} onPress={() => screen.go({ kind: "plugins", id: feature.id, title: feature.name })} />)}</View></Page>;
}
/** The row that leads there, only where there is something to set. */
export function FeatureSettingsRow({ go }: Pick<ScreenProps, "go">) {
  const features = useFeatures();
  return features.length ? <Row icon="extension-puzzle-outline" title="Plugins" detail={features.map(({ name }) => name).slice(0, 3).join(", ")} onPress={() => go({ kind: "plugins", title: "Plugins" })} /> : null;
}
