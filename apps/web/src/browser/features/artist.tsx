import { featureArtistPath, usedFeatures, type Feature } from "@mint/client/features";
import { readPanel, type FeaturePanel } from "@mint/client/feature-ui";
import { useFeatureLook, useFeatures } from "./api";
import { Blocks } from "./blocks";
import { useFeatureData } from "./load";
import { FeatureSurface } from "./surface";

/** What plugins know about an artist, on the artist's page. A plugin with nothing to say, or that doesn't answer, takes no room. */
export const ArtistParts = ({ name }: { name: string }) => <>{usedFeatures(useFeatures()).filter(({ artist }) => artist).map((feature) => <Part key={feature.id} feature={feature} name={name} />)}</>;

function Part({ feature, name }: { feature: Feature; name: string }) {
  const { data, reload, set } = useFeatureData<FeaturePanel>({ path: featureArtistPath(feature.id, name, useFeatureLook()), key: `artist:${feature.id}:${name}`, id: feature.id, place: "artist", read: readPanel });
  return data?.blocks.length ? <section aria-label={feature.name} className="mt-10"><FeatureSurface feature={feature} from={{ place: "artist" }} show={(screen) => set({ blocks: screen.blocks, colors: screen.colors })} reload={reload}>
    <Blocks blocks={data.blocks} name="artist:" />
  </FeatureSurface></section> : null;
}
