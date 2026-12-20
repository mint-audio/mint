import clsx from "clsx";
import { MoreHorizontal } from "lucide-react";
import { useState } from "react";
import { featurePanelPath, featurePanels, featureSilent, NO_PANEL, type Feature } from "@mint/client/features";
import { readPanel, type FeaturePanel } from "@mint/client/feature-ui";
import { likeableTrack } from "@/components/app/likes-store";
import { useFeatureLook, useFeatures } from "./api";
import { Blocks } from "./blocks";
import { FeatureGlyph } from "./icons";
import { useFeatureData } from "./load";
import { FeatureSurface } from "./surface";

/** The tab beside Queue and Lyrics: one feature's own, or "More" for several. None where nothing adds one. */
export function useFeatureTab() {
  const panels = featurePanels(useFeatures()), only = panels.length === 1 ? panels[0]! : undefined;
  return panels.length ? { id: "feature" as const, label: only?.name ?? "More", icon: ({ className }: { className?: string }) => only ? <FeatureGlyph icon={only.icon} className={className} /> : <MoreHorizontal className={className} aria-hidden /> } : null;
}

function Panel({ feature, song }: { feature: Feature; song: string }) {
  const look = useFeatureLook();
  const { data, error, waiting, reload, set } = useFeatureData<FeaturePanel>({ path: featurePanelPath(feature.id, song, look), key: `panel:${feature.id}:${song}`, id: feature.id, place: "panel", read: readPanel, hold: true });
  const again = <button type="button" onClick={reload} className="min-h-11 font-semibold text-fg hover:underline">Try again</button>;
  if (!data) return waiting ? <p role="status" aria-label="Loading" className="h-24" /> : <p role="status" className="py-8 text-center text-sm text-muted">{error?.gone ? NO_PANEL : <>{error?.message ?? featureSilent(feature.name)} {again}</>}</p>;
  return <FeatureSurface feature={feature} from={{ place: "panel" }} about={{ kind: "song", id: song }} show={(screen) => set({ blocks: screen.blocks, colors: screen.colors })} reload={reload}>
    {error && !error.gone && <p role="status" className="mb-3 text-sm text-muted">{error.message} {again}</p>}
    {data.blocks.length ? <Blocks blocks={data.blocks} small name="panel:" /> : <p className="py-8 text-center text-sm text-muted">{NO_PANEL}</p>}
  </FeatureSurface>;
}

/** What features have to say about the playing song. */
export function FeaturePanels({ song }: { song: string | undefined }) {
  const panels = featurePanels(useFeatures()), [chosen, choose] = useState<string | null>(null), panel = panels.find(({ id }) => id === chosen) ?? panels[0];
  if (!panel) return null;
  return <div className="feature-panel">
    {panels.length > 1 && <div className="mb-5 flex flex-wrap gap-2">{panels.map(({ id, name, icon }) => <button key={id} type="button" aria-pressed={id === panel.id} onClick={() => choose(id)}
      className={clsx("chip inline-flex min-h-11 items-center gap-2 rounded-full px-4 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-mint", id === panel.id ? "bg-fg text-bg" : "bg-elevated text-fg hover:bg-hover")}><FeatureGlyph icon={icon} className="size-4" />{name}</button>)}</div>}
    {likeableTrack(song) ? <Panel key={panel.id} feature={panel.feature} song={song} /> : <p className="py-8 text-center text-sm text-muted">{NO_PANEL}</p>}
  </div>;
}

/** The same as a card on the phone's one long page. */
export function FeaturePanelCard({ song }: { song: string | undefined }) {
  const tab = useFeatureTab();
  if (!tab) return null;
  return <section aria-label={tab.label} className="rounded-2xl bg-elevated/70 p-5"><h3 className="mb-4 text-base font-bold">{tab.label}</h3><FeaturePanels song={song} /></section>;
}
