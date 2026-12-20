import { useEffect, useState, type ReactNode } from "react";
import { FEATURE_NEWER, featurePageName, featureScreenPath, featureSilent, isAppPage, type Feature } from "@mint/client/features";
import { readScreen, screenHead, screenWash, type Screen } from "@mint/client/feature-ui";
import { useActionMenu } from "@/components/app/action-menu";
import { PageArt, usePageWash } from "@/components/app/page-wash";
import { Button } from "@/components/ui/primitives";
import { FeatureError, useFeature, useFeatureLook } from "./api";
import { Blocks, ButtonView } from "./blocks";
import { useFeatureData } from "./load";
import { AppPage } from "./app-page";
import { FeatureGone, Said, useLate } from "./said";
import { FeatureSurface, useSurface } from "./surface";

function Loading() {
  const shape = "animate-pulse bg-elevated motion-reduce:animate-none";
  return <div role="status" aria-label="Loading"><div className="collection-hero mb-8"><div className={`collection-hero-art ${shape}`} /><div className="flex-1 space-y-3"><div className={`h-4 w-24 rounded ${shape}`} /><div className={`h-12 w-2/3 rounded-lg ${shape}`} /><div className={`h-4 w-1/2 rounded ${shape}`} /></div></div>
    <div className="space-y-2">{[0, 1, 2].map((row) => <div key={row} className={`h-14 rounded-xl ${shape}`} />)}</div></div>;
}

/** Something is shown, but the newest didn't come. */
export function Quietly({ error, again }: { error: FeatureError; again: () => void }) {
  return <p role="status" className="mb-4 text-sm text-muted">{error.message} <button type="button" onClick={again} className="min-h-11 font-semibold text-fg hover:underline">Try again</button></p>;
}

function PageMenu({ screen }: { screen: Screen }) {
  const { run, feature } = useSurface();
  const menu = useActionMenu(feature.name, screen.more.map(({ label, tone, tap }, index) => ({ label, danger: tone === "danger", onSelect: () => void run.press(`more:${index}`, tap) })));
  return <>{menu.trigger({ className: "opacity-100!" })}{menu.menu}</>;
}

/** The page takes its colours from its own picture, as an album does, or else from the feature. */
function Wash({ picture, colors: [from, to] }: { picture?: string; colors: readonly [string, string] }) {
  return picture ? <PageArt src={picture} /> : <Colors from={from} to={to} />;
}
function Colors({ from, to }: { from: string; to: string }) { usePageWash(from, to, from); return null; }

/** One page of a feature, with everything Mint says itself: loading, silence, gone, too new. */
export function FeatureScreen({ feature, page, item, calm = false, headed = false }: { feature: Feature; page: string; item?: string; /** For administrators: no colours. */ calm?: boolean; /** The admin portal has said its name. */ headed?: boolean }) {
  const look = useFeatureLook(), place = item ? `${page}/${item}` : page;
  const { data: screen, error, waiting, reload, set } = useFeatureData<Screen | null>({ path: featureScreenPath(feature.id, page, item, look), key: `${feature.id}/${place}`, id: feature.id, place, read: readScreen });
  const late = useLate(waiting), every = screen?.refresh;
  useEffect(() => {
    if (!every) return;
    const timer = window.setInterval(() => { if (document.visibilityState === "visible") reload(); }, Math.max(5, every) * 1000);
    return () => window.clearInterval(timer);
    // `reload` only counts up.
  }, [every, place]);
  if (error?.gone) return <FeatureGone />;
  if (!screen) return late ? <Loading /> : waiting ? null : <Said title={error?.message ?? featureSilent(feature.name)}><Button variant="secondary" className="rounded-full" onClick={reload}>Try again</Button></Said>;
  const wash = screenWash(screen, feature.colors), hero = screen.blocks.some(({ kind }) => kind === "hero"), menu = screen.more.length > 0 && <PageMenu screen={screen} />;
  const head = hero ? null : screenHead(screen), button = head?.button && <ButtonView button={head.button} at="head" />, named = headed && head?.title === featurePageName(feature, page);
  return <FeatureSurface feature={feature} from={{ place: "page", page, item }} show={set} reload={reload}>
    {!calm && <Wash {...wash} />}
    {error && <Quietly error={error} again={reload} />}
    {screen.newer ? <Said title={FEATURE_NEWER}><Button variant="secondary" className="rounded-full" onClick={reload}>Try again</Button></Said> : <>
      {head && (!named || head.text || button || menu) && <header className="mb-6 flex items-center gap-3"><div className="min-w-0 flex-1">
        {!named && (headed ? <h2 className="break-words text-xl font-bold sm:text-2xl">{head.title}</h2> : <h1 className="break-words text-3xl font-extrabold tracking-tight sm:text-4xl">{head.title}</h1>)}
        {head.text && <p className={named ? "text-sm text-muted" : "mt-1.5 text-sm text-muted"}>{head.text}</p>}</div>{button}{menu}</header>}
      <Blocks blocks={head?.blocks ?? screen.blocks} menu={menu || undefined} />
    </>}
  </FeatureSurface>;
}

/** `/app/plugin/<id>/<page>[/<item>]` */
export function FeaturePage({ id, page, item }: { id: string; page: string; item?: string }) {
  const feature = useFeature(id);
  if (!feature?.on) return <FeatureGone />;
  const admin = feature.pages.find((one) => one.id === page)?.admin ?? false;
  if (isAppPage(feature, page)) return <AppPage feature={feature} place={{ page, item }} />;
  return <div className="feature-page mx-auto w-full max-w-[1100px] pb-10" aria-label={featurePageName(feature, page)}><FeatureScreen key={`${id}/${page}/${item ?? ""}`} feature={feature} page={page} item={item} calm={admin} /></div>;
}
