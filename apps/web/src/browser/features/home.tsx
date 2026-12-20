import { FEATURE_HOME, featureHomePath, readHomeCards, usedFeatures, type Feature, type HomeCard } from "@mint/client/features";
import type { FeatureCardInfo } from "@mint/client/feature-ui";
import { useFeatureLook, useFeatures } from "./api";
import { LeadCard } from "./blocks";
import { useFeatureData } from "./load";
import { FeatureSurface } from "./surface";

/** The row of large cards that lead Home. */
export const leadRowClass = "features -mx-[var(--space-page-gutter,0px)] flex snap-x scroll-px-[var(--space-page-gutter,0px)] gap-3 overflow-x-auto px-[var(--space-page-gutter,0px)] [scrollbar-width:none] sm:gap-4";

function Cards({ features, alone }: { features: Feature[]; alone: boolean }) {
  const look = useFeatureLook(), { data, reload } = useFeatureData<HomeCard[]>({ path: featureHomePath(look), key: FEATURE_HOME, place: "home", read: readHomeCards });
  // A feature that says nothing has no card; Home never waits for one.
  const cards = data?.flatMap(({ feature: id, card }, index) => { const feature = features.find((one) => one.id === id); return feature ? [<One key={`${id}:${index}`} feature={feature} card={card} reload={reload} at={`home:${index}`} />] : []; });
  return alone ? !!cards?.length && <ul aria-label="From your plugins" className={`${leadRowClass} mb-8`}>{cards}</ul> : cards;
}
const One = ({ feature, card, reload, at }: { feature: Feature; card: FeatureCardInfo; reload: () => void; at: string }) => <FeatureSurface feature={feature} from={{ place: "home" }} reload={reload}><LeadCard card={card} at={at} /></FeatureSurface>;

/** The cards of features among the large ones that lead Home, or `alone` while there is no music for others. */
export function FeatureHomeCards({ alone = false }: { alone?: boolean }) {
  const features = usedFeatures(useFeatures()).filter(({ home }) => home);
  return features.length > 0 && <Cards features={features} alone={alone} />;
}
