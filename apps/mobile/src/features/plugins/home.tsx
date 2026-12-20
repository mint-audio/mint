import React from "react";
import { FEATURE_HOME, featureHomePath, readHomeCards, usedFeatures, type Feature, type HomeCard } from "@mint/client/features";
import type { ScreenProps } from "../../types";
import { FeatureRow } from "../../ui/cards";
import { LeadCard } from "./blocks";
import { useFeatureData, useFeatureLook, useFeatures } from "./load";
import { FeatureSurface } from "./surface";

function Cards({ screen, features, alone }: { screen: ScreenProps; features: Feature[]; alone: boolean }) {
  const { data, reload } = useFeatureData<HomeCard[]>({ client: screen.client, path: featureHomePath(useFeatureLook()), key: FEATURE_HOME, place: "home", read: readHomeCards });
  // A feature that says nothing has no card; Home never waits for one.
  const cards = data?.flatMap(({ feature: id, card }, index) => {
    const feature = features.find(one => one.id === id);
    return feature ? [<FeatureSurface key={`${id}:${index}`} screen={screen} feature={feature} from={{ place: "home" }} reload={reload}><LeadCard card={card} at={`home:${index}`} /></FeatureSurface>] : [];
  });
  return alone ? !!cards?.length && <FeatureRow>{cards}</FeatureRow> : cards;
}
/** The cards of features among the large ones that lead Home, or `alone` while there is no music for others. */
export function FeatureHomeCards({ screen, alone = false }: { screen: ScreenProps; alone?: boolean }) {
  const features = usedFeatures(useFeatures()).filter(({ home }) => home);
  return features.length > 0 && <Cards screen={screen} features={features} alone={alone} />;
}
