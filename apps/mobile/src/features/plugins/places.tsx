import React from "react";
import { Pressable, View } from "react-native";
import { featurePlaces, splitPlaces, type FeaturePlace } from "@mint/client/features";
import type { Route } from "../../types";
import { over } from "../../hooks/useRoom";
import { MoreHorizontal } from "../../ui/icons";
import { Sheet, SheetRow, useSheet } from "../../ui/sheets";
import { Text } from "../../ui/text";
import { colors as c, tint } from "../../ui/theme";
import { FEATURE_GLYPHS, FeatureGlyph } from "./icons";
import { useFeatures } from "./load";
import { f } from "./styles";
import { featureRoute } from "./surface";

const to = ({ feature, page, name }: FeaturePlace): Route => ({ ...featureRoute(feature, page.id), title: name });

/** The coloured tiles beside Liked Songs and Downloads. */
export const useFeatureTiles = () => featurePlaces(useFeatures()).map(place => ({ key: `${place.feature.id}/${place.page.id}`, label: place.name, icon: FEATURE_GLYPHS[place.icon], colors: place.feature.colors, route: to(place) }));

/** Whether the open page belongs to a place. A feature with one entry is marked on all of its pages. */
export const isOpen = ({ feature, page }: FeaturePlace, open: Route | undefined) => open?.kind === "plugin" && open.id === feature.id && (open.page === page.id || feature.pages.filter(({ menu, admin }) => menu && !admin).length < 2);

/** In the sidebar of a wide window, after Your Library. */
export function FeatureSideRows({ go, styles: st, colors: w, open: showing }: { go(route: Route): void; /** Those of the rows around it. */ styles: { place: object; placeOn: object; placeText: object }; colors: { text: string; muted: string; lit: string }; /** The page that is open. */ open?: Route }) {
  const places = featurePlaces(useFeatures()), { shown, more } = splitPlaces(places, 3), open = useSheet();
  const row = (key: string, label: string, icon: React.ReactNode, dot: boolean, press: () => void, on = false) => <Pressable key={key} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ selected: on }} onPress={press} style={state => [st.place, on && st.placeOn, over(state) && !on && { backgroundColor: tint(0.06) }]}>
    {icon}<Text numberOfLines={1} style={[st.placeText, { color: on ? w.text : w.muted, flex: 1 }]}>{label}</Text>{dot && <View accessibilityLabel="New messages" style={f.dot} />}</Pressable>;
  return <>{shown.map(place => row(`${place.feature.id}/${place.page.id}`, place.name, <FeatureGlyph icon={place.icon} size={21} color={isOpen(place, showing) ? w.lit : w.muted} />, place.feature.unseen > 0, () => go(to(place)), isOpen(place, showing)))}
    {more.length > 0 && row("more", "More", <MoreHorizontal size={21} color={w.muted} />, more.some(({ feature }) => feature.unseen > 0), () => open(close => <Sheet title="Plugins" close={close}>{more.map(place => <SheetRow key={`${place.feature.id}/${place.page.id}`} label={place.name} icon={<FeatureGlyph icon={place.icon} size={23} color={c.strong} />} onPress={() => { close(); go(to(place)); }} />)}</Sheet>))}</>;
}
