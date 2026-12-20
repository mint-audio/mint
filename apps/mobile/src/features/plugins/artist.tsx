// What plugins know about an artist, on the artist's page.
import React from "react";
import { View } from "react-native";
import { readPanel, type FeaturePanel } from "@mint/client/feature-ui";
import { featureArtistPath, usedFeatures, type Feature } from "@mint/client/features";
import type { ScreenProps } from "../../types";
import { Blocks } from "./blocks";
import { useFeatureData, useFeatureLook, useFeatures } from "./load";
import { FeatureSurface } from "./surface";

/** A plugin with nothing to say, or that doesn't answer, takes no room. */
export const ArtistParts = ({ screen, name }: { screen: ScreenProps; name: string }) => <>{usedFeatures(useFeatures()).filter(({ artist }) => artist).map(feature => <Part key={feature.id} screen={screen} feature={feature} name={name} />)}</>;

function Part({ screen, feature, name }: { screen: ScreenProps; feature: Feature; name: string }) {
  const { data, reload, set } = useFeatureData<FeaturePanel>({ client: screen.client, path: featureArtistPath(feature.id, name, useFeatureLook()), key: `artist:${feature.id}:${name}`, id: feature.id, place: "artist", read: readPanel });
  return data?.blocks.length ? <View style={{ marginTop: 28, paddingHorizontal: 16 }}><FeatureSurface screen={screen} feature={feature} from={{ place: "artist" }} show={next => set({ blocks: next.blocks, colors: next.colors })} reload={reload}>
    <Blocks blocks={data.blocks} name="artist:" />
  </FeatureSurface></View> : null;
}
