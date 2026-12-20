import { useEffect } from "react";
import type { AppPlace } from "@mint/client/app-page";
import type { Feature } from "@mint/client/features";
import { artworkUrl } from "@mint/client/wrapped";
import { PageArt, usePageWash } from "@/components/app/page-wash";
import { Button } from "@/components/ui/primitives";
import { keyFocus } from "@/lib/shortcuts";
import { apps, useApps } from "./apps";
import { Said, useLate } from "./said";

const Colors = ({ colors: [from, via, to] }: { colors: [string, string, string] }) => { usePageWash(from, via, to); return null; };

/** A page a plugin draws itself: the frame that lies here, and what Mint says until it is there. */
export function AppPage({ feature, place }: { feature: Feature; place: AppPlace }) {
  const { frames, shown, wash } = useApps(), { page, item } = place, mine = shown?.feature === feature.id ? frames.find(({ key }) => key === shown.key) : undefined, colors = mine && wash[mine.key];
  useEffect(() => { apps.show(feature, { page, ...(item ? { item } : {}) }); }, [feature, page, item]);
  useEffect(() => () => apps.hide(), []);
  const late = useLate(!mine?.ready && !mine?.error);
  // The keys are the page's as soon as it is there, unless somebody is writing.
  const ready = !!mine?.ready;
  useEffect(() => { if (ready && keyFocus(document.activeElement, true)) document.querySelector<HTMLIFrameElement>(`iframe[data-app-page="${CSS.escape(apps.get().shown?.key ?? "")}"]`)?.focus({ preventScroll: true }); }, [ready, page, item]);
  return <>
    {colors && ("song" in colors ? <PageArt src={artworkUrl(colors.song)} /> : <Colors colors={colors.colors} />)}
    {mine?.error && !ready ? <Said title={mine.error}><Button variant="secondary" className="rounded-full" onClick={() => apps.again(mine.key)}>Try again</Button></Said>
      : !ready && late && <div role="status" aria-label={`Opening ${feature.name}`} className="space-y-6"><div className="h-14 w-40 animate-pulse rounded-2xl bg-white/10 motion-reduce:animate-none" /><div className="min-h-64 animate-pulse rounded-3xl bg-white/10 motion-reduce:animate-none" /></div>}
  </>;
}
