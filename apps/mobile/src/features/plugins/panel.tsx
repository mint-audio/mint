import React, { useState } from "react";
import { ScrollView, View } from "react-native";
import { readPanel, type FeaturePanel } from "@mint/client/feature-ui";
import { featurePanelPath, featurePanels, featureSilent, NO_PANEL, uuid, type Feature } from "@mint/client/features";
import type { ScreenProps } from "../../types";
import { MoreHorizontal } from "../../ui/icons";
import { Chip } from "../../ui/primitives";
import { Text } from "../../ui/text";
import { Blocks } from "./blocks";
import { FEATURE_GLYPHS } from "./icons";
import { isGone, useFeatureData, useFeatureLook, useFeatures } from "./load";
import { Quietly } from "./page";
import { f } from "./styles";
import { FeatureSurface } from "./surface";

/** The tab beside Lyrics and Up next: one feature's own, or "More" for several. None where nothing adds one. */
export function useFeatureTab() {
  const panels = featurePanels(useFeatures()), only = panels.length === 1 ? panels[0]! : undefined;
  return panels.length ? { label: only?.name ?? "More", icon: only ? FEATURE_GLYPHS[only.icon] : MoreHorizontal } : null;
}
const Nothing = ({ text = NO_PANEL }) => <Text style={[f.note, f.middle, { paddingVertical: 32 }]}>{text}</Text>;

function Panel({ screen, feature, song }: { screen: ScreenProps; feature: Feature; song: string }) {
  const look = useFeatureLook();
  const { data, error, waiting, reload, set } = useFeatureData<FeaturePanel>({ client: screen.client, path: featurePanelPath(feature.id, song, look), key: `panel:${feature.id}:${song}`, id: feature.id, place: "panel", read: readPanel, hold: true });
  if (!data) return waiting ? <View accessible accessibilityLabel="Loading" style={{ height: 96 }} /> : isGone(error) ? <Nothing /> : <View style={{ paddingVertical: 24 }}><Quietly error={error ?? new Error(featureSilent(feature.name))} again={reload} /></View>;
  return <FeatureSurface screen={screen} feature={feature} from={{ place: "panel" }} about={{ kind: "song", id: song }} show={next => set({ blocks: next.blocks, colors: next.colors })} reload={reload}>
    {!!error && !isGone(error) && !screen.offline && <Quietly error={error} again={reload} />}
    {data.blocks.length ? <Blocks blocks={data.blocks} small name="panel:" /> : <Nothing />}
  </FeatureSurface>;
}

/** What features have to say about the playing song. */
export function FeaturePanels({ screen }: { screen: ScreenProps }) {
  const panels = featurePanels(useFeatures()), [chosen, choose] = useState<string | null>(null), panel = panels.find(({ id }) => id === chosen) ?? panels[0], song = uuid(screen.player.current?.id);
  if (!panel) return null;
  return <ScrollView style={{ flex: 1 }} contentContainerStyle={f.panel} keyboardShouldPersistTaps="handled">
    {panels.length > 1 && <ScrollView horizontal showsHorizontalScrollIndicator={false} style={[f.bleed, { marginBottom: 18 }]} contentContainerStyle={f.tabs}>{panels.map(({ id, name }) => <Chip key={id} label={name} active={id === panel.id} onPress={() => choose(id)} />)}</ScrollView>}
    {song ? <Panel key={panel.id} screen={screen} feature={panel.feature} song={song} /> : <Nothing />}
  </ScrollView>;
}
